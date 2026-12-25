//! OpenAI-compatible transport.

mod sse;
mod think;
mod thinking;
#[cfg(feature = "test-transport")]
#[doc(hidden)]
pub mod test_transport;
#[cfg(test)]
mod tests;

pub use think::ThinkFilter;
pub use thinking::{Thinking, ThinkingApi};
pub use tokio_util::sync::CancellationToken;

use crate::{config::ConfigError, prompt::Prompt, ProviderConfig};
use reqwest::{
    header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    redirect::Policy, Client, RequestBuilder, Response, StatusCode, Url,
};
use serde::Deserialize;
use std::time::Duration;
use thiserror::Error;
use zeroize::Zeroizing;

/// Return the versioned base, keeping any gateway prefix. Request paths are
/// appended to this URL, never joined from the domain root.
pub fn normalize_base_url(raw: &str) -> Result<Url, ConfigError> {
    let raw = raw.trim();
    if raw.contains(char::is_whitespace) || raw.contains('\\') || !raw.contains("://") {
        return Err(ConfigError::InvalidUrl);
    }
    let mut url = Url::parse(raw).map_err(|_| ConfigError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https") || !url.has_host()
        || !url.username().is_empty() || url.password().is_some()
        || url.query().is_some() || url.fragment().is_some()
    {
        return Err(ConfigError::InvalidUrl);
    }
    let path = url.path().trim_end_matches('/');
    let prefix = path
        .strip_suffix("/chat/completions")
        .or_else(|| path.strip_suffix("/models"))
        .unwrap_or(path)
        .trim_end_matches('/');
    let versioned = prefix
        .rsplit('/')
        .next()
        .and_then(|s| s.strip_prefix('v'))
        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
    let path = if versioned { prefix.to_owned() } else { format!("{prefix}/v1") };
    url.set_path(&path);
    Ok(url)
}

#[derive(Debug, Error)]
pub enum LlmError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error("请先选择模型")]
    MissingModel,
    #[error("已取消生成")]
    Cancelled,
    #[error("模型服务连接或响应超时")]
    Timeout,
    #[error("无法连接或读取模型服务响应，请检查服务地址和网络")]
    Transport,
    #[error("模型服务返回 HTTP {0}。{1}")]
    Http(StatusCode, &'static str),
    #[error("模型服务报告生成失败")]
    Provider,
    #[error("模型服务响应格式不正确")]
    InvalidResponse,
    #[error("模型服务响应超过大小限制")]
    ResponseTooLarge,
    #[error("回复超过模型输出上限，请在设置中调高上限或填 0 后重试")]
    OutputLimit,
    #[error("生成中断，回复不完整")]
    Incomplete,
    #[error("模型未返回有效回复正文")]
    EmptyReply,
}

impl From<reqwest::Error> for LlmError {
    fn from(err: reqwest::Error) -> Self {
        // Do not surface URLs, remote error bodies or provider-echoed headers.
        if err.is_timeout() { Self::Timeout } else { Self::Transport }
    }
}

const MAX_RESPONSE: usize = 8 * 1024 * 1024;

/// The desktop OpenAI preset uses Chat Completions without a reasoning budget.
pub const OPENAI_PRESET_MODEL: &str = "gpt-6-luna";

/// One immutable provider and a reusable connection pool. Rebuild the client
/// after changing providers or rotating the referenced credential.
#[derive(Clone)]
pub struct OpenAiClient {
    http: Client,
    headers: HeaderMap,
    base: Url,
    model: String,
    temperature: f32,
    max_tokens: u32,
    stream: bool,
    thinking: Option<Thinking>,
    optional_off: bool,
    timeout: Option<Duration>,
}

impl OpenAiClient {
    pub fn with_thinking(mut self, choice: Thinking) -> Self {
        self.thinking = Some(choice);
        self.optional_off = false;
        self
    }

    pub async fn new(provider: &ProviderConfig) -> Result<Self, LlmError> {
        provider.validate()?;
        let key = provider.resolve_api_key().await?;
        Self::build(provider, key.as_ref().map(|k| k.expose_secret()))
    }

    /// Test an unsaved credential without storing it in the configuration or
    /// overwriting a working keyring entry.
    pub fn with_temporary_key(provider: &ProviderConfig, key: &str) -> Result<Self, LlmError> {
        provider.validate()?;
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ConfigError::InvalidHeader.into());
        }
        Self::build(provider, Some(key))
    }

    fn build(provider: &ProviderConfig, key: Option<&str>) -> Result<Self, LlmError> {
        let mut headers = HeaderMap::new();
        if let Some(key) = key {
            let value = Zeroizing::new(format!("Bearer {key}"));
            let mut value = HeaderValue::from_str(&value)
                .map_err(|_| ConfigError::InvalidHeader)?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        for (name, value) in &provider.custom_headers {
            let name = HeaderName::try_from(name)
                .map_err(|_| ConfigError::InvalidHeader)?;
            let mut value = HeaderValue::from_str(value)
                .map_err(|_| ConfigError::InvalidHeader)?;
            value.set_sensitive(true);
            headers.insert(name, value);
        }
        // A redirect could forward conversation text or private headers.
        let mut builder = Client::builder().redirect(Policy::none());
        let base = normalize_base_url(&provider.base_url)?;
        let timeout = (provider.timeout_ms != 0).then(|| Duration::from_millis(provider.timeout_ms));
        if let Some(duration) = timeout {
            builder = builder.timeout(duration);
        }
        let http = builder.build()?;
        let api = ThinkingApi::default_off(&base, &provider.model);
        Ok(Self {
            http,
            headers,
            base,
            model: provider.model.clone(),
            temperature: provider.temperature,
            max_tokens: provider.max_tokens,
            stream: provider.stream,
            thinking: provider.thinking.or_else(|| api.map(|api| Thinking { api, enabled: false })),
            optional_off: provider.thinking.is_none() && api.is_some(),
            timeout,
        })
    }

    fn endpoint(&self, segments: &[&str]) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut().expect("validated HTTP URL").extend(segments);
        url
    }

    /// Check credentials and response shape without sending any conversation.
    pub async fn test_connection(&self) -> Result<(), LlmError> {
        self.list_models().await.map(|_| ())
    }

    pub async fn list_models(&self) -> Result<Vec<String>, LlmError> {
        Self::decode_models(self.send(self.models_request()).await?).await
    }

    async fn send(&self, request: RequestBuilder) -> reqwest::Result<Response> {
        #[cfg(feature = "test-transport")]
        if self.base.as_str() == test_transport::BASE_URL {
            return test_transport::send(request).await;
        }
        request.send().await
    }

    fn models_request(&self) -> RequestBuilder {
        self.http.get(self.endpoint(&["models"])).headers(self.headers.clone())
    }

    async fn decode_models(response: Response) -> Result<Vec<String>, LlmError> {
        #[derive(Deserialize)]
        struct Model {
            id: String,
        }
        #[derive(Deserialize)]
        struct Models {
            data: Vec<Model>,
        }

        let bytes = read_limited(check_status(response)?).await?;
        let models: Models = serde_json::from_slice(&bytes)
            .map_err(|_| LlmError::InvalidResponse)?;
        Ok(models.data.into_iter().map(|m| m.id).collect())
    }

    /// Emits only visible deltas. Returns their concatenation on successful
    /// completion. Callers must never accept a partial response on error.
    /// Cancellation drops the in-flight request even while awaiting headers.
    pub async fn stream_chat_completion(
        &self,
        prompt: &Prompt,
        cancel: &CancellationToken,
        on_delta: impl FnMut(&str),
    ) -> Result<String, LlmError> {
        if cancel.is_cancelled() {
            return Err(LlmError::Cancelled);
        }
        let request = self.chat_request(prompt)?;
        let pending = async {
            let response = self.send(request).await?;
            if self.optional_off && rejects_options(response.status()) {
                // Only retry an unverified default. Never silently change an
                // explicit choice, including a verified "off".
                drop(response);
                return self.send(self.request_with(prompt, None)).await;
            }
            Ok(response)
        };
        let reply = self.receive_chat(pending, cancel, on_delta);
        // The optional compatibility retry shares the original time budget.
        match self.timeout {
            Some(limit) => tokio::time::timeout(limit, reply).await.map_err(|_| LlmError::Timeout)?,
            None => reply.await,
        }
    }

    fn chat_request(&self, prompt: &Prompt) -> Result<RequestBuilder, LlmError> {
        if self.model.trim().is_empty() {
            return Err(LlmError::MissingModel);
        }
        Ok(self.request_with(prompt, self.thinking))
    }

    fn budget_field(&self) -> &'static str {
        if self.base.host_str() == Some("api.openai.com") && self.thinking.is_some() {
            "max_completion_tokens"
        } else {
            "max_tokens"
        }
    }

    fn request_with(&self, prompt: &Prompt, thinking: Option<Thinking>) -> RequestBuilder {
        let mut body = serde_json::json!({
            "model": self.model,
            "temperature": self.temperature,
            "stream": self.stream,
            "messages": [
                { "role": "system", "content": prompt.system },
                { "role": "user", "content": prompt.user },
            ]
        });
        if let Some(choice) = thinking {
            choice.api.apply(&mut body, choice.enabled);
        }
        if self.max_tokens != 0 {
            body[self.budget_field()] = self.max_tokens.into();
        }
        self.post_chat(&body, self.stream)
    }

    fn post_chat(&self, body: &serde_json::Value, stream: bool) -> RequestBuilder {
        let accept = if stream {
            "text/event-stream"
        } else {
            "application/json"
        };
        self.http.post(self.endpoint(&["chat", "completions"]))
            .headers(self.headers.clone())
            .header(ACCEPT, accept)
            .json(body)
    }

    async fn receive_chat(
        &self,
        pending: impl std::future::Future<Output = reqwest::Result<Response>>,
        cancel: &CancellationToken,
        mut on_delta: impl FnMut(&str),
    ) -> Result<String, LlmError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(LlmError::Cancelled),
            result = async {
                let response = pending.await?;
                if self.thinking.is_some_and(|t| t.enabled) && rejects_options(response.status()) {
                    return Err(LlmError::Http(response.status(), "请检查请求设置，或在「生成偏好」重新检测深度思考"));
                }
                self.decode_chat(check_status(response)?, cancel, &mut on_delta).await
            } => result,
        }
    }

    async fn decode_chat(
        &self,
        response: Response,
        cancel: &CancellationToken,
        on_delta: &mut impl FnMut(&str),
    ) -> Result<String, LlmError> {
        let json = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|value| value.split(';').next())
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"));
        let mut reply = Reply::default();
        if self.stream && !json {
            reply.read_stream(response, cancel, on_delta).await?;
        } else {
            let bytes = read_limited(response).await?;
            if cancel.is_cancelled() {
                return Err(LlmError::Cancelled);
            }
            reply.packet(&bytes, on_delta)?;
        }
        if cancel.is_cancelled() {
            return Err(LlmError::Cancelled);
        }
        let tail = reply.filter.finish();
        reply.emit(&tail, on_delta)?;
        if cancel.is_cancelled() {
            return Err(LlmError::Cancelled);
        }
        if reply.text.trim().is_empty() {
            return Err(LlmError::EmptyReply);
        }
        Ok(reply.text)
    }
}

fn rejects_options(status: StatusCode) -> bool {
    matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY)
}

fn check_status(response: Response) -> Result<Response, LlmError> {
    let status = response.status();
    if !status.is_success() {
        let hint = match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                "请检查 API Key 和权限"
            }
            StatusCode::NOT_FOUND => "请检查 Base URL 和模型名称",
            StatusCode::TOO_MANY_REQUESTS => "请检查配额或稍后重试",
            _ => "请检查模型服务配置",
        };
        return Err(LlmError::Http(status, hint));
    }
    Ok(response)
}

async fn read_limited(mut response: Response) -> Result<Vec<u8>, LlmError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
            return Err(LlmError::ResponseTooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct Packet {
    // Usage-only events have an empty array. Never echo a provider error.
    #[serde(default)]
    choices: Vec<Choice>,
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Choice {
    #[serde(default)]
    index: usize,
    delta: Option<Content>,
    message: Option<Content>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Content {
    // Separate reasoning and tool-call fields are deliberately ignored.
    content: Option<String>,
}

#[derive(Default)]
struct Reply {
    text: String,
    filter: ThinkFilter,
    stopped: bool,
}

impl Reply {
    fn emit(
        &mut self,
        text: &str,
        on_delta: &mut impl FnMut(&str),
    ) -> Result<(), LlmError> {
        // Models frequently leave blank lines before and after an initial
        // reasoning span. Preserve all paragraph breaks once the reply starts.
        let text = if self.text.is_empty() { text.trim_start() } else { text };
        if text.is_empty() {
            return Ok(());
        }
        if self.text.len().saturating_add(text.len()) > MAX_RESPONSE {
            return Err(LlmError::ResponseTooLarge);
        }
        self.text.push_str(text);
        on_delta(text);
        Ok(())
    }

    fn packet(
        &mut self,
        data: &[u8],
        on_delta: &mut impl FnMut(&str),
    ) -> Result<(), LlmError> {
        let packet: Packet = serde_json::from_slice(data)
            .map_err(|_| LlmError::InvalidResponse)?;
        if packet.error.is_some() {
            return Err(LlmError::Provider);
        }
        if let Some(choice) = packet.choices.into_iter().find(|c| c.index == 0) {
            match choice.finish_reason.as_deref() {
                Some("stop") => self.stopped = true,
                Some("length") => return Err(LlmError::OutputLimit),
                Some(_) => return Err(LlmError::Incomplete),
                None => {}
            }
            if let Some(text) = choice
                .delta
                .or(choice.message)
                .and_then(|delta| delta.content)
            {
                let visible = self.filter.push(&text);
                self.emit(&visible, on_delta)?;
            }
        }
        Ok(())
    }

    async fn read_stream(
        &mut self,
        mut response: Response,
        cancel: &CancellationToken,
        on_delta: &mut impl FnMut(&str),
    ) -> Result<(), LlmError> {
        let mut frames = sse::Decoder::default();
        while let Some(chunk) = response.chunk().await? {
            if cancel.is_cancelled() {
                return Err(LlmError::Cancelled);
            }
            for &byte in &chunk {
                let Some(event) = frames.byte(byte)? else { continue };
                if self.event(&event, cancel, on_delta)? {
                    return Ok(());
                }
            }
        }
        if let Some(event) = frames.finish()? {
            if self.event(&event, cancel, on_delta)? {
                return Ok(());
            }
        }
        // No [DONE] or explicit stop means a dropped connection, not a reply.
        if self.stopped { Ok(()) } else { Err(LlmError::Incomplete) }
    }

    fn event(
        &mut self,
        data: &str,
        cancel: &CancellationToken,
        on_delta: &mut impl FnMut(&str),
    ) -> Result<bool, LlmError> {
        if cancel.is_cancelled() {
            return Err(LlmError::Cancelled);
        }
        if data.trim() == "[DONE]" {
            return Ok(true);
        }
        if !data.trim().is_empty() {
            self.packet(data.as_bytes(), on_delta)?;
        }
        Ok(false)
    }
}
