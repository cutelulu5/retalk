use super::*;
use bytes::Bytes;
use http_body::{Body, Frame};
use std::{future, pin::Pin, task::{Context, Poll}};
use tokio::time::timeout;

#[test]
fn base_urls_are_canonical_idempotent_and_preserve_gateways() {
    for (input, expected) in [
        (" https://api.example.com ", "https://api.example.com/v1"),
        ("https://api.example.com/v1/", "https://api.example.com/v1"),
        ("https://api.example.com/v1/chat/completions/", "https://api.example.com/v1"),
        ("http://127.0.0.1:11434", "http://127.0.0.1:11434/v1"),
        ("http://[::1]:8080/v1/models", "http://[::1]:8080/v1"),
        ("https://host/gateway/v1/chat/completions", "https://host/gateway/v1"),
        ("https://host/api", "https://host/api/v1"),
        ("https://host/api/v4/", "https://host/api/v4"),
    ] {
        let url = normalize_base_url(input).unwrap();
        assert_eq!(url.as_str(), expected);
        assert_eq!(normalize_base_url(url.as_str()).unwrap(), url);
    }
    for bad in [
        "",
        "no scheme",
        "file:///v1",
        "ftp://host",
        "https://x?api_key=abc",
        "https://x/v1#models",
        "https://user:pw@x",
    ] {
        assert!(normalize_base_url(bad).is_err(), "{bad}");
    }
}

fn prompt() -> Prompt {
    Prompt {
        system: "只输出正文".into(),
        user: "明天见".into(),
    }
}

/// In-memory HTTP frames, including an indefinitely pending body. Exercise the
/// same reqwest Response::chunk decoding without requiring a listening socket.
struct Frames {
    data: Bytes,
    chunk_size: usize,
    stall: bool,
}

impl Body for Frames {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.data.is_empty() {
            return if self.stall { Poll::Pending } else { Poll::Ready(None) };
        }
        let n = self.chunk_size.min(self.data.len());
        Poll::Ready(Some(Ok(Frame::data(self.data.split_to(n)))))
    }
}

fn response(text: &str, size: usize, stall: bool) -> Response {
    let body = Frames {
        data: Bytes::copy_from_slice(text.as_bytes()),
        chunk_size: size,
        stall,
    };
    http::Response::builder()
        .header(CONTENT_TYPE, "text/event-stream")
        .body(reqwest::Body::wrap(body))
        .unwrap()
        .into()
}

#[tokio::test]
async fn requests_include_the_right_path_model_headers_and_only_two_messages() {
    let p = ProviderConfig {
        base_url: "https://example.org/gateway/v1/chat/completions".into(),
        api_key_ref: "env://CARGO_PKG_VERSION".into(),
        custom_headers: [("X-Project".into(), "retalk-test".into())].into(),
        ..Default::default()
    };
    let client = OpenAiClient::new(&p).await.unwrap();
    let get = client.models_request().build().unwrap();
    assert_eq!(get.method(), http::Method::GET);
    assert_eq!(get.url().path(), "/gateway/v1/models");
    assert!(get.body().is_none());
    let post = client.chat_request(&prompt()).unwrap().build().unwrap();
    assert_eq!(post.method(), http::Method::POST);
    assert_eq!(post.url().path(), "/gateway/v1/chat/completions");
    for req in [&get, &post] {
        assert_eq!(req.headers()[AUTHORIZATION], format!("Bearer {}", env!("CARGO_PKG_VERSION")));
        assert!(req.headers()[AUTHORIZATION].is_sensitive());
        assert_eq!(req.headers()["x-project"], "retalk-test");
    }
    assert_eq!(post.headers()[ACCEPT], "text/event-stream");
    let payload: serde_json::Value = serde_json::from_slice(
            post.body().unwrap().as_bytes().unwrap(),
        )
        .unwrap();
    assert_eq!(payload["model"], p.model);
    assert_eq!(payload["stream"], true);
    assert_eq!(payload["max_tokens"], p.max_tokens);
    assert_eq!(payload["messages"], serde_json::json!([
        {"role":"system","content":"只输出正文"}, {"role":"user","content":"明天见"}
    ]));
}

#[tokio::test]
async fn openai_preset_uses_completion_budget_only_on_the_official_endpoint() {
    for (url, official) in [("https://api.openai.com/v1", true), ("https://example.org/v1", false)] {
        let provider = ProviderConfig {
            base_url: url.into(),
            model: OPENAI_PRESET_MODEL.into(),
            ..Default::default()
        };
        let client = OpenAiClient::new(&provider).await.unwrap();
        let request = client.chat_request(&prompt()).unwrap().build().unwrap();
        let body: serde_json::Value =
            serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
        if official {
            assert_eq!(body["max_completion_tokens"], provider.max_tokens);
            assert_eq!(body["reasoning_effort"], "none");
            assert!(body.get("max_tokens").is_none());
        } else {
            assert_eq!(body["max_tokens"], provider.max_tokens);
            assert!(body.get("max_completion_tokens").is_none());
            assert!(body.get("reasoning_effort").is_none());
        }
    }
}

#[tokio::test]
async fn thinking_uses_one_verified_switch_for_streaming_and_json() {
    for stream in [false, true] {
        for url in ["http://192.168.1.2:8006/v1", "http://localhost:8000/v1", "http://[::1]:8000/v1"] {
            let provider = ProviderConfig {
                base_url: url.into(), model: "custom-model".into(), stream, ..Default::default()
            };
            let client = OpenAiClient::new(&provider).await.unwrap();
            let body = |client: &OpenAiClient| {
                let req = client.chat_request(&prompt()).unwrap().build().unwrap();
                serde_json::from_slice::<serde_json::Value>(req.body().unwrap().as_bytes().unwrap()).unwrap()
            };
            assert_eq!(body(&client)["chat_template_kwargs"]["enable_thinking"], false);
            assert!(client.optional_off);
            for enabled in [false, true] {
                for api in [ThinkingApi::Template, ThinkingApi::Thinking, ThinkingApi::Effort] {
                    let configured = client.clone().with_thinking(Thinking { api, enabled });
                    assert!(!configured.optional_off);
                    let payload = body(&configured);
                    assert_eq!(payload["stream"], stream);
                    let fields = ["chat_template_kwargs", "thinking", "reasoning_effort"];
                    assert_eq!(fields.iter().filter(|k| payload.get(**k).is_some()).count(), 1);
                    match api {
                        ThinkingApi::Template => assert_eq!(payload["chat_template_kwargs"]["enable_thinking"], enabled),
                        ThinkingApi::Thinking => assert_eq!(payload["thinking"]["type"], if enabled { "enabled" } else { "disabled" }),
                        ThinkingApi::Effort => assert_eq!(payload["reasoning_effort"], if enabled { "medium" } else { "none" }),
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn list_decoder_handles_models_status_and_bad_payloads() {
    let ok = http::Response::new(
        r#"{"data":[{"id":"one"},{"id":"two","owned_by":"local"}]}"#,
    );
    assert_eq!(OpenAiClient::decode_models(ok.into()).await.unwrap(), ["one","two"]);
    let err = http::Response::builder()
        .status(401)
        .body("invalid key: sk-private")
        .unwrap();
    let error = OpenAiClient::decode_models(err.into()).await.unwrap_err();
    assert!(matches!(error, LlmError::Http(StatusCode::UNAUTHORIZED, _)));
    assert!(!error.to_string().contains("sk-private"));
    let bad = http::Response::new("<html>");
    assert!(matches!(OpenAiClient::decode_models(bad.into()).await, Err(LlmError::InvalidResponse)));
}

#[tokio::test]
async fn split_http_and_sse_boundaries_filter_reasoning_and_stop_at_done() {
    let s = concat!(
        ": keep-alive\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":null}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"内部\",\"content\":\"<t\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"hink>不能展示</th\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"ink>你好\"}},{\"index\":1,\"delta\":{\"content\":\"另一选项\"}}]}\n\n",
        "data: {\"choices\":[\n",
        "data: {\"delta\":{\"content\":\"，明天见！\"},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"total_tokens\":20}}\n\n",
        "data: [DONE]\n\n",
        "data: ignore garbage after DONE\n\n"
    );
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    for size in [1, 2, 3, 7, 29, 1000] {
        let mut deltas = vec![];
        let result = client
            .receive_chat(
                future::ready(Ok(response(s, size, false))),
                &CancellationToken::new(),
                |part| deltas.push(part.to_owned()),
            )
            .await
            .unwrap();
        assert_eq!(deltas, ["你好", "，明天见！"]);
        assert_eq!(result, deltas.concat());
    }
}

#[tokio::test]
async fn accepts_explicit_stop_on_eof_and_non_streaming_json() {
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    let event = "data: {\"choices\":[{\"delta\":{\"content\":\"答复<\"},\"finish_reason\":\"stop\"}]}";
    let text = client
        .receive_chat(
            future::ready(Ok(response(event, 2, false))),
            &CancellationToken::new(),
            |_| {},
        )
        .await;
    assert_eq!(text.unwrap(), "答复<");
    for stream in [false, true] {
        let p = ProviderConfig {
            stream,
            ..Default::default()
        };
        let client = OpenAiClient::new(&p).await.unwrap();
        let req = client.chat_request(&prompt()).unwrap().build().unwrap();
        assert!(!req.headers().contains_key(AUTHORIZATION));
        assert_eq!(req.headers()[ACCEPT], if stream { "text/event-stream" } else { "application/json" });
        let json = http::Response::builder()
            .header(CONTENT_TYPE, "application/json; charset=utf-8")
            .body(
                r#"{"choices":[{"message":{"content":"<think>隐藏</think>您好！"}}]}"#,
            )
            .unwrap();
        let text = client
            .receive_chat(
                future::ready(Ok(json.into())),
                &CancellationToken::new(),
                |_| {},
            )
            .await
            .unwrap();
        assert_eq!(text, "您好！");
    }
}

#[tokio::test]
async fn truncated_or_failed_generation_cannot_be_accepted_as_a_complete_reply() {
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    for (data, expected) in [
        (
            "data: {\"choices\":[{\"delta\":{\"content\":\"半句\"}}]}\n\n",
            LlmError::Incomplete,
        ),
        (
            "data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\n",
            LlmError::OutputLimit,
        ),
        ("data: {\"error\":{\"message\":\"sk-private\"}}\n\n", LlmError::Provider),
        ("data: broken\n\n", LlmError::InvalidResponse),
        (
            "data: {\"choices\":[{\"delta\":{\"content\":\"<think>内部\"}}]}\n\ndata: [DONE]\n\n",
            LlmError::EmptyReply,
        ),
    ] {
        let result = client
            .receive_chat(
                future::ready(Ok(response(data, 11, false))),
                &CancellationToken::new(),
                |_| {},
            )
            .await;
        assert_eq!(result.unwrap_err().to_string(), expected.to_string());
    }
}

#[tokio::test]
async fn cancellation_before_connect_never_starts_the_request() {
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    let token = CancellationToken::new();
    token.cancel();
    let result = client.stream_chat_completion(&prompt(), &token, |_| panic!()).await;
    assert!(matches!(result, Err(LlmError::Cancelled)));
}

#[tokio::test]
async fn cancellation_interrupts_stalled_headers_and_stalled_body() {
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    for headers in [false, true] {
        let token = CancellationToken::new();
        let pending = async {
            if !headers {
                future::pending::<()>().await;
            }
            Ok(response(": ping\n\n", 3, true))
        };
        let cancel = async {
            tokio::task::yield_now().await;
            token.cancel();
        };
        let result = timeout(
                Duration::from_secs(2),
                async {
                    let (result, ()) = tokio::join!(client.receive_chat(pending, &token, |_| panic!()), cancel);
                    result
                },
            )
            .await
            .unwrap();
        assert!(matches!(result, Err(LlmError::Cancelled)));
    }
}

#[tokio::test]
async fn cancellation_from_the_first_callback_suppresses_buffered_events() {
    let part = "data: {\"choices\":[{\"delta\":{\"content\":\"字\"}}]}\n\n";
    let stream = format!("{part}{part}data: [DONE]\n\n");
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    let token = CancellationToken::new();
    let mut text = String::new();
    let result = client
        .receive_chat(
            future::ready(Ok(response(&stream, stream.len(), false))),
            &token,
            |s| {
                text.push_str(s);
                token.cancel();
            },
        )
        .await;
    assert_eq!(text, "字");
    assert!(matches!(result, Err(LlmError::Cancelled)));
}

#[tokio::test]
async fn blank_lines_surrounding_reasoning_do_not_reach_the_ui() {
    let client = OpenAiClient::new(&ProviderConfig::default()).await.unwrap();
    let mut sse = String::new();
    for content in [
        "\n<think>私密",
        "内容</think>",
        "\n",
        "\n您好",
        "\n\n下周见。",
    ] {
        let packet = serde_json::json!({"choices":[{"delta": {"content":content}}]});
        sse.push_str(&format!("data: {packet}\n\n"));
    }
    sse.push_str("data: [DONE]\n\n");
    let mut deltas = Vec::new();
    let reply = client
        .receive_chat(
            future::ready(Ok(response(&sse, 1, false))),
            &CancellationToken::new(),
            |delta| deltas.push(delta.to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(deltas, ["您好", "\n\n下周见。"]);
    assert_eq!(reply, "您好\n\n下周见。");
}

#[tokio::test]
async fn optional_output_budget_and_flash_thinking_are_provider_specific() {
    for (host, model) in [
        ("api.deepseek.com", "deepseek-flash"),
        ("api.deepseek.com", "other"),
        ("example.org", "deepseek-flash"),
        ("api.openai.com", OPENAI_PRESET_MODEL),
    ] {
        for max_tokens in [0, 8192, 16384] {
            let provider = ProviderConfig {
                base_url: format!("https://{host}/v1"),
                model: model.into(),
                max_tokens,
                timeout_ms: 0,
                ..Default::default()
            };
            let client = OpenAiClient::new(&provider).await.unwrap();
            let req = client.chat_request(&prompt()).unwrap().build().unwrap();
            let body: serde_json::Value =
                serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
            if host == "api.deepseek.com" && model == "deepseek-flash" {
                assert_eq!(body["thinking"]["type"], "disabled");
            } else {
                assert!(body.get("thinking").is_none());
            }
            for field in ["max_tokens", "max_completion_tokens"] {
                let expected = max_tokens > 0 && ((field == "max_completion_tokens") == (host == "api.openai.com"));
                assert_eq!(body.get(field).and_then(|n| n.as_u64()), expected.then_some(max_tokens.into()));
            }
        }
    }
}
