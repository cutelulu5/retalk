//! Chat Completions HTTP/SSE over loopback, or in memory if bind is denied.
//! The desktop, credentials, OCR and role store are all test-local.
use async_trait::async_trait;
use retalk_app::coordinator::{Coordinator, Phase, Preview, OVERLAY_SIZE};
use retalk_core::{
    config::{AppConfig, RoleMemory},
    llm::test_transport,
    ocr::{LocalOcrManager, OcrEngine, OcrError},
    OcrBox, Rect, RelationshipRole, ScreenPoint,
};
use retalk_platform::{
    compute_overlay_position, HotkeySpec, MockPlatformBackend, PlatformBackend, PlatformEvent::*,
    RgbaImage, ScreenRect,
};
use serde_json::{json, Value};
use std::{
    sync::{atomic::{AtomicUsize, Ordering}, Arc},
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, DuplexStream},
    net::TcpListener,
    sync::{mpsc, watch, Mutex},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(5);

struct MockOcr {
    header: &'static str,
    visible: &'static str,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl OcrEngine for MockOcr {
    fn name(&self) -> &str { "mock" }

    async fn recognize(&self, image: &RgbaImage) -> Result<Vec<OcrBox>, OcrError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(image.dimensions(), (640, 480));
        // Even an OCR engine returning spurious words below the mask should
        // have no access to the actual pixels of the editor.
        assert_eq!(image.get_pixel(25, 396).0, [255; 4]);
        assert_eq!(image.get_pixel(25, 106).0, [0; 4]);
        if self.visible == "OCR_ERROR" { return Err(OcrError::CliFailed); }
        let mut boxes = vec![
            OcrBox::new(self.header, Rect::new(20, 12, 80, 35), 1.0),
            OcrBox::new("周五能交付吗？", Rect::new(28, 96, 176, 118), 1.0),
        ];
        if self.visible == "发送" {
            boxes.push(OcrBox::new("发送", Rect::new(554, 441, 615, 466), 1.0));
        } else if !self.visible.is_empty() {
            boxes.push(OcrBox::new(self.visible, Rect::new(25, 397, 242, 419), 1.0));
        }
        Ok(boxes)
    }
}

struct App {
    platform: Arc<MockPlatformBackend>,
    ocr_calls: Arc<AtomicUsize>,
    coordinator: Coordinator,
    ui: watch::Receiver<Preview>,
    dir: TempDir,
}

impl App {
    fn new(draft: &str, visible: &'static str, configure: impl FnOnce(&mut AppConfig)) -> Self {
        Self::with_ocr(draft, Some(visible), configure)
    }

    fn with_ocr(draft: &str, visible: Option<&'static str>, configure: impl FnOnce(&mut AppConfig)) -> Self {
        Self::with_header(draft, visible, "小陈", configure)
    }

    fn with_header(
        draft: &str, visible: Option<&'static str>, header: &'static str,
        configure: impl FnOnce(&mut AppConfig),
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let platform = Arc::new(MockPlatformBackend::new());
        platform.set_draft(draft);
        let mut config = AppConfig::default();
        configure(&mut config);
        let ocr_calls = Arc::new(AtomicUsize::new(0));
        let ocr = visible.map(|visible| LocalOcrManager::new(MockOcr {
            header, visible, calls: ocr_calls.clone(),
        }));
        let coordinator = Coordinator::start(
            platform.clone(), ocr, config, dir.path().join("roles.json"),
        ).unwrap();
        let ui = coordinator.subscribe();
        Self { platform, ocr_calls, coordinator, ui, dir }
    }

    fn key(&self, key: retalk_platform::PlatformEvent) {
        assert!(self.platform.emit(key).unwrap());
    }

    async fn wait(&mut self, phase: Phase) -> Preview {
        timeout(LIMIT, self.ui.wait_for(|ui| ui.phase == phase)).await.unwrap().unwrap().clone()
    }

    async fn idle(&mut self) {
        let view = self.wait(Phase::Idle).await;
        assert!(!view.visible());
        assert!(view.text.is_empty() && view.contact.is_empty());
        assert!(!self.platform.preview_key_grabbed());
    }
}

enum Server {
    Tcp(TcpListener),
    Memory(Mutex<mpsc::UnboundedReceiver<DuplexStream>>),
}

trait Connection: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> Connection for T {}

impl Server {
    async fn start() -> Self {
        match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => Self::Tcp(listener),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Self::Memory(Mutex::new(test_transport::listen()))
            }
            Err(e) => panic!("cannot start test server: {e}"),
        }
    }

    fn configure(&self, cfg: &mut AppConfig) {
        cfg.providers[0].base_url = match self {
            Self::Tcp(listener) => format!("http://{}/v1", listener.local_addr().unwrap()),
            Self::Memory(_) => test_transport::BASE_URL.into(),
        };
        cfg.providers[0].model = "test-model".into();
    }

    async fn request(&self) -> Request {
        timeout(LIMIT, async {
            let stream: Box<dyn Connection> = match self {
                Self::Tcp(listener) => Box::new(listener.accept().await.unwrap().0),
                Self::Memory(listener) => Box::new(listener.lock().await.recv().await.unwrap()),
            };
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            assert_eq!(line, "POST /v1/chat/completions HTTP/1.1\r\n");
            let mut length = None;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" { break; }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut bytes = vec![0; length.unwrap()];
            reader.read_exact(&mut bytes).await.unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["model"], "test-model");
            assert_eq!(body["stream"], true);
            let prompt = body["messages"][1]["content"].as_str().unwrap().to_owned();
            Request { stream: reader.into_inner(), prompt }
        }).await.unwrap()
    }
}

struct Request {
    stream: Box<dyn Connection>,
    prompt: String,
}

impl Request {
    async fn open(&mut self) {
        self.stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
    }

    async fn delta(&mut self, text: &str) {
        let event = json!({"choices": [{"delta":{"content":text}}]});
        self.stream.write_all(format!("data: {event}\n\n").as_bytes()).await.unwrap();
    }

    async fn done(mut self, text: &str) {
        self.delta(text).await;
        self.stream.write_all(b"data: [DONE]\n\n").await.unwrap();
    }

    async fn disconnected(&mut self) {
        let result = timeout(LIMIT, self.stream.read(&mut [0; 1])).await.unwrap();
        assert!(matches!(result, Ok(0)) || result.is_err_and(|e| matches!(
            e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
        )));
    }
}

#[tokio::test]
async fn direct_reply_streams_and_only_a_completed_tab_inserts() {
    let server = Server::start().await;
    let mut app = App::new("", "", |c| server.configure(c));
    assert_eq!(app.platform.trigger(), Some(HotkeySpec::parse("Alt+R").unwrap()));
    let caret = ScreenRect { x: 85, y: 90, width: 1, height: 20 };
    app.platform.set_native_caret(Some(caret));
    app.key(TriggerHotkey);
    let mut req = server.request().await;
    assert!(req.prompt.contains("mode=\"direct_reply\""));
    assert!(req.prompt.contains("周五能交付吗？"));
    assert!(!req.prompt.contains("raw_draft"));
    req.open().await;
    req.delta("<think>不应展示</think>收到").await;
    let view = timeout(LIMIT, app.ui.wait_for(|ui| ui.text == "收到")).await.unwrap().unwrap().clone();
    assert_eq!(view.phase, Phase::Streaming);
    assert_eq!(view.contact, "小陈");
    assert_eq!(view.role, RelationshipRole::Auto);
    assert_eq!(view.position, ScreenPoint { x: 85, y: 118 });
    assert!(!view.polish);
    assert!(app.platform.preview_key_grabbed());
    assert_eq!(app.platform.draft(), "");
    req.done("，我先确认排期。").await;
    let ready = app.wait(Phase::Ready).await;
    assert_eq!(ready.text, "收到，我先确认排期。");
    // Distinguish insertion from a destructive replacement even on this path.
    app.platform.set_draft("补充：");
    app.key(PreviewAccept);
    app.idle().await;
    assert_eq!(app.platform.draft(), "补充：收到，我先确认排期。");
    assert!(!app.platform.emit(PreviewAccept).unwrap());
}

#[tokio::test]
async fn polish_uses_full_draft_masks_pii_then_replaces_after_unmask() {
    let server = Server::start().await;
    let mut app = App::new("联系13800138000\n周五确实来不及", "周五确实来不及", |c| {
        server.configure(c);
        c.privacy.pii_masking = true;
    });
    app.key(TriggerHotkey);
    let mut req = server.request().await;
    assert!(req.prompt.contains("mode=\"polish_draft\""));
    assert!(req.prompt.contains("联系[PHONE_1]\n周五确实来不及"));
    assert!(!req.prompt.contains("13800138000"));
    req.open().await;
    req.delta("周五无法交付，请联系[PH").await;
    req.done("ONE_1]。").await;
    let preview = app.wait(Phase::Ready).await;
    assert!(preview.polish);
    let rect = app.platform.get_active_window().unwrap().rect;
    let anchor = ScreenRect { x: 230, y: 432, width: 1, height: 0 };
    assert_eq!(preview.position, compute_overlay_position(anchor, OVERLAY_SIZE, rect));
    assert_eq!(preview.text, "周五无法交付，请联系13800138000。");
    app.key(PreviewAccept);
    app.idle().await;
    assert_eq!(app.platform.draft(), preview.text);
}

#[tokio::test]
async fn escape_interrupts_the_http_body_releases_grab_and_preserves_draft() {
    let server = Server::start().await;
    let mut app = App::new("原稿不能丢", "原稿不能丢", |c| server.configure(c));
    app.key(TriggerHotkey);
    let mut req = server.request().await;
    req.open().await;
    req.delta("正在生成").await;
    timeout(LIMIT, app.ui.wait_for(|ui| ui.text == "正在生成")).await.unwrap().unwrap();
    // Both keys travel through the same FIFO while the server withholds DONE.
    // Tab must not paste the partial body, even momentarily.
    app.key(PreviewAccept);
    app.key(PreviewCancel);
    app.idle().await;
    req.disconnected().await;
    assert_eq!(app.platform.draft(), "原稿不能丢");
}

#[tokio::test]
async fn unknown_contact_never_uses_a_shared_window_title_or_remembers_roles() {
    let server = Server::start().await;
    let mut app = App::with_header("", Some(""), "e-", |c| server.configure(c));
    let mut window = app.platform.get_active_window().unwrap();
    window.title = "微信".into();
    app.platform.set_active_window(window);
    app.key(TriggerHotkey);
    let mut first = server.request().await;
    assert!(first.prompt.contains("<contact_remark></contact_remark>"));
    assert!(first.prompt.contains("周五能交付吗？"));
    assert!(app.wait(Phase::Streaming).await.contact.is_empty());
    app.key(PreviewSwitchRole);
    first.disconnected().await;
    let mut second = server.request().await;
    assert!(second.prompt.contains("甲方 / 客户"));
    second.open().await;
    second.done("收到").await;
    let view = app.wait(Phase::Ready).await;
    assert!(view.contact.is_empty());
    assert_eq!(view.role, RelationshipRole::Client);
    assert!(!app.dir.path().join("roles.json").exists());
    app.key(PreviewCancel);
    app.idle().await;
    app.key(TriggerHotkey);
    let again = server.request().await;
    assert_eq!(again.prompt, first.prompt);
    app.coordinator.shutdown().await;
}

#[tokio::test]
async fn switching_roles_and_regenerating_reuse_capture_and_remember_the_contact() {
    let server = Server::start().await;
    let mut app = App::new("", "", |c| server.configure(c));
    app.key(TriggerHotkey);
    let mut first = server.request().await;
    app.key(PreviewSwitchRole);
    first.disconnected().await;
    let mut second = server.request().await;
    assert!(second.prompt.contains("甲方 / 客户"));
    second.open().await;
    second.done("第一版").await;
    assert_eq!(app.wait(Phase::Ready).await.role, RelationshipRole::Client);
    app.coordinator.choose_role(RelationshipRole::Leader);
    let mut third = server.request().await;
    assert!(third.prompt.contains("领导 / 上级"));
    third.open().await;
    third.delta("旧版").await;
    app.key(PreviewRegenerate);
    third.disconnected().await;
    let mut fourth = server.request().await;
    assert_eq!(third.prompt, fourth.prompt);
    fourth.open().await;
    fourth.done("新版").await;
    assert_eq!(app.wait(Phase::Ready).await.text, "新版");
    assert_eq!(app.ocr_calls.load(Ordering::SeqCst), 1);
    let path = app.dir.path().join("roles.json");
    let roles = RoleMemory::load_from(&path).unwrap();
    assert_eq!(roles.lookup("Mock", "小陈"), Some(&RelationshipRole::Leader));
    assert!(!std::fs::read_to_string(path).unwrap().contains("小陈"));
    app.key(PreviewCancel);
    app.idle().await;
    app.key(TriggerHotkey);
    let again = server.request().await;
    assert_eq!(again.prompt, third.prompt);
    assert_eq!(app.ocr_calls.load(Ordering::SeqCst), 2);
    app.coordinator.shutdown().await;
    assert!(!app.platform.preview_key_grabbed());
}

#[tokio::test]
async fn blocked_window_and_repeat_trigger_discard_the_previous_session() {
    let server = Server::start().await;
    let mut app = App::new("", "", |c| server.configure(c));
    app.key(TriggerHotkey);
    let mut pending = server.request().await;
    let mut win = app.platform.get_active_window().unwrap();
    win.app_name = r"C:\Vault\KeePassXC.EXE".into();
    app.platform.set_active_window(win);
    app.key(TriggerHotkey);
    app.idle().await;
    pending.disconnected().await;
    assert_eq!(app.ocr_calls.load(Ordering::SeqCst), 1);
    assert!(!app.platform.preview_key_grabbed());
}

#[tokio::test]
async fn truncated_stream_and_changed_draft_cannot_be_applied() {
    let server = Server::start().await;
    let mut app = App::new("原草稿", "原草稿", |c| server.configure(c));
    app.key(TriggerHotkey);
    let mut req = server.request().await;
    req.open().await;
    req.delta("截断").await;
    drop(req);
    let failed = app.wait(Phase::Error).await;
    assert!(failed.can_retry);
    assert!(!failed.text.contains("截断"));
    app.key(PreviewAccept);
    app.key(PreviewRegenerate);
    let mut req = server.request().await;
    req.open().await;
    req.done("新回复").await;
    app.wait(Phase::Ready).await;
    app.platform.set_draft("手动更改后的草稿");
    app.key(PreviewAccept);
    assert!(!app.wait(Phase::Error).await.can_retry);
    assert!(!app.platform.preview_key_grabbed());
    assert_eq!(app.platform.draft(), "手动更改后的草稿");
    app.idle().await;
}

#[tokio::test]
async fn wechat_missing_short_draft_and_empty_editor_with_send_button() {
    let server = Server::start().await;
    for (draft, ocr, polish) in [
        ("你这", "", true), ("", "发送", false), ("", "被误识别的草稿", false),
        ("明天讨论下方案，", "另一段内容", true),
    ] {
        let mut app = App::new(draft, ocr, |c| server.configure(c));
        app.platform.set_monitor_work_area(Some(ScreenRect { x: 0, y: 0, width: 1280, height: 900 }));
        app.key(TriggerHotkey);
        let mut req = server.request().await;
        if polish {
            assert!(req.prompt.contains("mode=\"polish_draft\""));
            assert!(req.prompt.contains(&format!("<raw_draft>{draft}</raw_draft>")));
        } else {
            assert!(req.prompt.contains("mode=\"direct_reply\""));
            assert!(!req.prompt.contains("raw_draft"));
        }
        assert!(!req.prompt.contains("被误识别的草稿"));
        assert!(!req.prompt.contains("另一段内容"));
        req.open().await;
        req.done("周五可以交付。").await;
        let ready = app.wait(Phase::Ready).await;
        assert_eq!(ready.polish, polish);
        assert_eq!(ready.position, ScreenPoint { x: 230, y: 440 });
        assert_eq!(app.platform.draft(), draft);
        app.key(PreviewAccept);
        app.idle().await;
        assert_eq!(app.platform.draft(), "周五可以交付。");
    }
}

#[tokio::test]
async fn missing_ocr_allows_rewriting_and_explains_what_empty_prediction_needs() {
    let server = Server::start().await;
    let mut app = App::with_ocr("", None, |config| server.configure(config));
    app.key(TriggerHotkey);
    let unavailable = app.wait(Phase::Error).await;
    assert!(unavailable.text.contains("OCR"));
    assert!(!unavailable.can_retry);
    assert!(!app.platform.preview_key_grabbed());

    app.platform.set_draft("明早十点前可以");
    app.key(TriggerHotkey);
    let mut request = server.request().await;
    assert!(request.prompt.contains("<raw_draft>明早十点前可以</raw_draft>"));
    request.open().await;
    request.done("明早十点前没问题。").await;
    assert!(app.wait(Phase::Ready).await.polish);
    app.coordinator.accept();
    app.idle().await;
    assert_eq!(app.platform.draft(), "明早十点前没问题。");
    assert_eq!(app.ocr_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn long_draft_and_reply_survive_conflicting_or_failed_ocr() {
    let server = Server::start().await;
    let text = format!("前文\n{}\n后文，", "这是很长的草稿".repeat(700));
    let reply = "这是生成的回复。".repeat(300);
    for ocr in ["完全不同的文字", "OCR_ERROR"] {
        let mut app = App::new(&text, ocr, |c| server.configure(c));
        app.key(TriggerHotkey);
        let mut req = server.request().await;
        assert!(req.prompt.contains(&format!("<raw_draft>{text}</raw_draft>")));
        assert!(!req.prompt.contains("完全不同的文字"));
        assert_eq!(req.prompt.contains("周五能交付吗？"), ocr != "OCR_ERROR");
        req.open().await;
        req.done(&reply).await;
        assert_eq!(app.wait(Phase::Ready).await.text, reply);
        app.key(PreviewAccept);
        app.idle().await;
        assert_eq!(app.platform.draft(), reply);
    }
}

#[tokio::test]
async fn default_role_and_credential_failure_are_recoverable_without_network() {
    let mut app = App::new("", "", |c| {
        c.default_role = RelationshipRole::Vendor;
        c.providers[0].api_key_ref = "env://RETALK_MISSING_CREDENTIAL_93B03B".into();
    });
    app.key(TriggerHotkey);
    let failure = app.wait(Phase::Error).await;
    assert_eq!(failure.role, RelationshipRole::Vendor);
    assert!(failure.text.contains("环境变量"));
    app.key(PreviewSwitchRole);
    timeout(LIMIT, app.ui.wait_for(|ui| ui.phase == Phase::Error && ui.role == RelationshipRole::Colleague))
        .await.unwrap().unwrap();
    let roles = RoleMemory::load_from(app.dir.path().join("roles.json")).unwrap();
    assert_eq!(roles.lookup("Mock", "小陈"), Some(&RelationshipRole::Colleague));
    app.key(PreviewCancel);
    app.idle().await;
}

#[tokio::test]
async fn switching_between_editors_in_the_same_window_blocks_both_kinds_of_write() {
    let server = Server::start().await;
    for original in ["", "同一段草稿"] {
        let mut app = App::new(original, "", |config| server.configure(config));
        app.platform.set_editor_id("editor-one");
        app.key(TriggerHotkey);
        let mut request = server.request().await;
        request.open().await;
        request.done("建议回复").await;
        app.wait(Phase::Ready).await;
        app.platform.set_editor_id("editor-two");
        app.coordinator.accept();
        let view = app.wait(Phase::Error).await;
        assert!(view.text.contains("输入框已切换"));
        assert_eq!(app.platform.draft(), original);
        assert!(!app.platform.preview_key_grabbed());
    }
}

#[tokio::test]
async fn focus_loss_dismisses_preview_without_touching_the_new_window() {
    let server = Server::start().await;
    let mut app = App::new("原稿", "原稿", |config| server.configure(config));
    app.key(TriggerHotkey);
    let mut req = server.request().await;
    req.open().await;
    req.done("建议回复").await;
    app.wait(Phase::Ready).await;
    let mut next = app.platform.get_active_window().unwrap();
    next.id += 1;
    app.platform.set_active_window(next);
    app.platform.set_draft("另一窗口");
    app.idle().await;
    assert_eq!(app.platform.draft(), "另一窗口");
    assert!(!app.platform.emit(PreviewAccept).unwrap());
}
