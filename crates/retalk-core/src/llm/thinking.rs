//! Only a successful on/off comparison can unlock the model's switch.
use super::{check_status, read_limited, rejects_options, LlmError, OpenAiClient};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::IpAddr;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingApi {
    Template,
    Thinking,
    Effort,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Thinking {
    pub api: ThinkingApi,
    pub enabled: bool,
}

fn local(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        Err(_) => host == "localhost",
    }
}

impl ThinkingApi {
    pub(super) fn default_off(url: &Url, model: &str) -> Option<Self> {
        match (url.host_str(), model) {
            (Some("api.openai.com"), super::OPENAI_PRESET_MODEL) => Some(Self::Effort),
            (Some("api.deepseek.com"), "deepseek-flash") => Some(Self::Thinking),
            _ if local(url) => Some(Self::Template),
            _ => None,
        }
    }

    pub(super) fn apply(self, body: &mut Value, enabled: bool) {
        match self {
            Self::Template => body["chat_template_kwargs"] = json!({"enable_thinking": enabled}),
            Self::Thinking => {
                body["thinking"] = json!({"type": if enabled { "enabled" } else { "disabled" }})
            }
            Self::Effort => body["reasoning_effort"] = json!(if enabled { "medium" } else { "none" }),
        }
    }
}

// Never retain or display the probe's reasoning text. A 200 response alone
// is insufficient: some servers silently ignore unrecognized parameters.
fn reasoning(value: &Value) -> Result<bool, LlmError> {
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return Err(LlmError::Provider);
    }
    let message = &value["choices"][0]["message"];
    let text = message["content"].as_str().unwrap_or("").trim();
    let separate = ["reasoning", "reasoning_content"]
        .iter()
        .any(|key| message[*key].as_str().is_some_and(|s| !s.trim().is_empty()));
    let tokens = value["usage"]["completion_tokens_details"]["reasoning_tokens"].as_u64();
    let tagged = text
        .to_ascii_lowercase()
        .strip_prefix("<think>")
        .is_some_and(|s| !s.split("</think>").next().unwrap_or("").trim().is_empty());
    if separate || tokens.unwrap_or(0) > 0 || tagged {
        return Ok(true);
    }
    if text.is_empty() {
        return Err(LlmError::InvalidResponse);
    }
    Ok(false)
}

impl OpenAiClient {
    /// Explicit settings action only. Never send a real prompt.
    pub async fn probe_thinking(&self) -> Result<Option<ThinkingApi>, LlmError> {
        use ThinkingApi::*;
        if self.model.trim().is_empty() {
            return Err(LlmError::MissingModel);
        }
        let candidates: &[ThinkingApi] = match self.base.host_str() {
            Some("api.openai.com") => &[Effort],
            Some("api.deepseek.com") => &[Thinking],
            _ if local(&self.base) => &[Template, Thinking, Effort],
            _ => &[Thinking, Effort, Template],
        };
        'api: for &api in candidates {
            for enabled in [true, false] {
                let mut body = json!({
                    "model": self.model,
                    "messages": [
                        {"role":"system", "content":"只输出结果。"},
                        {"role":"user", "content":"17乘以23等于多少？"}
                    ],
                    "stream": false,
                });
                body[if self.base.host_str() == Some("api.openai.com") {
                    "max_completion_tokens"
                } else {
                    "max_tokens"
                }] = 64.into();
                api.apply(&mut body, enabled);
                let response = self.send(self.post_chat(&body, false)).await?;
                if rejects_options(response.status()) {
                    continue 'api;
                }
                let bytes = read_limited(check_status(response)?).await?;
                let data = serde_json::from_slice(&bytes).map_err(|_| LlmError::InvalidResponse)?;
                if reasoning(&data)? != enabled {
                    continue 'api;
                }
            }
            return Ok(Some(api));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_evidence_counts_as_reasoning() {
        for message in [
            json!({"reasoning":"x"}),
            json!({"reasoning_content":"x"}),
            json!({"content":"<think>work</think>391"}),
        ] {
            assert!(reasoning(&json!({"choices":[{"message":message}]})).unwrap());
        }
        let mut value = json!({"choices":[{"message":{"content":"391","reasoning":null}}]});
        assert!(!reasoning(&value).unwrap());
        value["usage"] = json!({"completion_tokens_details":{"reasoning_tokens":5}});
        assert!(reasoning(&value).unwrap());
        value["error"] = json!({"message":"provider failure"});
        assert!(reasoning(&value).is_err());
        assert!(reasoning(&json!({"choices":[]})).is_err());
    }
}
