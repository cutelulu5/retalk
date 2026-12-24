//! A single owner serializes native input transactions, OCR and generation.
//! Only the current future is polled. Replacing it also drops its HTTP body or
//! the OCR manager's frame guard, so late results cannot revive a preview.

use retalk_core::{
    config::{AppConfig, RoleMemory},
    layout_parser::{is_email_window, parse_context, ChatArea},
    llm::{CancellationToken, OpenAiClient},
    ocr::LocalOcrManager,
    privacy::PiiMasker,
    prompt::{build_masked_prompt, build_prompt},
    ChatContext, Rect, RelationshipRole, ReplyMode, ScreenPoint,
};
use retalk_platform::{
    compute_overlay_position, ActiveWindowInfo, HotkeySpec, PlatformBackend, PlatformEvent,
    PlatformResult, ScreenRect,
};
use std::{
    future::{pending, Future},
    path::PathBuf,
    pin::Pin,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use tokio::{
    sync::{mpsc as channel, watch},
    task::JoinHandle,
    time::sleep,
};

pub const OVERLAY_SIZE: (u32, u32) = (480, 204);
pub const ROLES: [RelationshipRole; 5] = [
    RelationshipRole::Auto,
    RelationshipRole::Client,
    RelationshipRole::Leader,
    RelationshipRole::Vendor,
    RelationshipRole::Colleague,
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Capturing,
    Streaming,
    Ready,
    Error,
}

/// The UI never needs a screenshot, the draft, the prompt or the credentials.
#[derive(Clone, Default)]
pub struct Preview {
    pub phase: Phase,
    /// A capture or paste failure has no reusable context or grabbed keys.
    pub can_retry: bool,
    pub position: ScreenPoint,
    pub polish: bool,
    pub contact: String,
    pub role: RelationshipRole,
    pub text: String,
}

impl Preview {
    pub fn visible(&self) -> bool {
        matches!(self.phase, Phase::Streaming | Phase::Ready | Phase::Error)
    }
}

pub struct Coordinator {
    actions: channel::UnboundedSender<Action>,
    view: watch::Receiver<Preview>,
    worker: Option<JoinHandle<()>>,
}

impl Coordinator {
    /// Start inside a Tokio runtime. An explicit path keeps test profiles and
    /// the real user's role memory separate.
    pub fn start(
        backend: Arc<dyn PlatformBackend>,
        ocr: impl Into<Option<LocalOcrManager>>,
        config: AppConfig,
        roles_path: PathBuf,
    ) -> PlatformResult<Self> {
        config.validate()?;
        let trigger = HotkeySpec::parse(&config.hotkeys.trigger)?;
        let roles = RoleMemory::load_from(&roles_path)?;
        let (keys, events) = mpsc::channel();
        let (actions, input) = channel::unbounded_channel();
        let (ui, view) = watch::channel(Preview::default());
        backend.start_event_loop(trigger, keys)?;
        // The platform contract uses a blocking std receiver. It must never
        // hold up the GUI or occupy a Tokio worker while waiting for a key.
        let tx = actions.clone();
        thread::Builder::new().name("retalk-events".into()).spawn(move || {
            for event in events {
                if tx.send(Action::Key(event)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Action::Stop);
        })?;
        let driver = Driver {
            backend,
            ocr: ocr.into().map(Arc::new),
            config,
            roles,
            roles_path,
            ui,
            session: None,
            grabbed: false,
            cancel: CancellationToken::new(),
            job: Box::pin(pending()),
        };
        let worker = tokio::spawn(driver.run(input));
        Ok(Self { actions, view, worker: Some(worker) })
    }

    pub fn subscribe(&self) -> watch::Receiver<Preview> {
        self.view.clone()
    }

    pub fn choose_role(&self, role: RelationshipRole) {
        let _ = self.actions.send(Action::Choose(role));
    }

    pub fn accept(&self) {
        let _ = self.actions.send(Action::Key(PlatformEvent::PreviewAccept));
    }

    pub fn regenerate(&self) {
        let _ = self.actions.send(Action::Key(PlatformEvent::PreviewRegenerate));
    }

    pub fn cancel(&self) {
        let _ = self.actions.send(Action::Key(PlatformEvent::PreviewCancel));
    }

    pub async fn shutdown(mut self) {
        let _ = self.actions.send(Action::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.await;
        }
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        let _ = self.actions.send(Action::Stop);
    }
}

struct Session {
    window: ActiveWindowInfo,
    chat: ChatContext,
    mode: ReplyMode,
    editor_id: Option<String>,
    caret: Option<ScreenRect>,
}

impl Session {
    fn polish(&self) -> bool {
        matches!(self.mode, ReplyMode::PolishDraft { .. })
    }
}

enum Action {
    Key(PlatformEvent),
    Choose(RelationshipRole),
    Captured(Box<Session>),
    Completed(String),
    Expire,
    Stop,
}

type Job = Pin<Box<dyn Future<Output = PlatformResult<Action>> + Send>>;

struct Driver {
    backend: Arc<dyn PlatformBackend>,
    ocr: Option<Arc<LocalOcrManager>>,
    config: AppConfig,
    roles: RoleMemory,
    roles_path: PathBuf,
    ui: watch::Sender<Preview>,
    session: Option<Box<Session>>,
    grabbed: bool,
    cancel: CancellationToken,
    job: Job,
}

impl Driver {
    async fn run(mut self, mut input: channel::UnboundedReceiver<Action>) {
        loop {
            let action = tokio::select! {
                biased;
                cmd = input.recv() => Ok(cmd.unwrap_or(Action::Stop)),
                result = &mut self.job => result,
                // The platform event stream has no focus-change event. Don't
                // leave preview shortcuts active over an unrelated window.
                _ = sleep(Duration::from_millis(250)), if self.session.is_some() => {
                    if self.session.as_ref().is_some_and(|s| self.check_target(&s.window).is_err()) {
                        Ok(Action::Key(PlatformEvent::PreviewCancel))
                    } else {
                        continue;
                    }
                }
            };
            if matches!(action, Ok(Action::Stop)) {
                break;
            }
            if let Err(err) = action.and_then(|a| self.handle(a)) {
                self.error(err.to_string());
            }
        }
    }

    fn handle(&mut self, action: Action) -> PlatformResult<()> {
        use PlatformEvent::*;
        match action {
            Action::Key(TriggerHotkey) => self.trigger()?,
            Action::Captured(session) => {
                self.check_target(&session.window)?;
                // Window titles can be shared by every conversation in an app.
                // Use the same contact as the prompt, or no identity at all.
                let contact = session.chat.contact_name.as_deref();
                let role = contact.and_then(|name| self.roles.lookup(&session.window.app_name, name))
                    .unwrap_or(&self.config.default_role).clone();
                let anchor = (session.chat.x_main_left > 0).then_some(session.chat.input_anchor);
                let position = overlay_position(
                    self.backend.as_ref(), &session.window, session.caret, anchor,
                );
                self.backend.set_preview_key_grab(true)?;
                self.grabbed = true;
                self.ui.send_modify(|ui| {
                    ui.position = position;
                    ui.polish = session.polish();
                    ui.contact = contact.unwrap_or_default().to_owned();
                    ui.role = role;
                });
                self.session = Some(session);
                self.generate()?;
            }
            Action::Completed(text) => {
                self.job = Box::pin(pending());
                if text.trim().is_empty() {
                    return Err("模型未返回有效回复正文".into());
                }
                self.ui.send_modify(|ui| {
                    ui.text = text;
                    ui.phase = Phase::Ready;
                });
            }
            Action::Key(PreviewAccept) => self.accept()?,
            Action::Key(PreviewCancel) | Action::Expire => self.clear()?,
            Action::Key(PreviewRegenerate) => self.generate()?,
            Action::Key(PreviewSwitchRole) => {
                let current = self.ui.borrow().role.clone();
                let next = ROLES.iter().position(|r| r == &current).map_or(0, |i| (i + 1) % ROLES.len());
                self.choose_role(ROLES[next].clone())?;
            }
            Action::Choose(role) => self.choose_role(role)?,
            Action::Stop => unreachable!(),
        }
        Ok(())
    }

    fn trigger(&mut self) -> PlatformResult<()> {
        self.clear()?;
        let win = self.backend.get_active_window()?;
        if self.config.privacy.is_blocked(&win.app_name) {
            return Ok(());
        }
        self.ui.send_modify(|ui| {
            ui.phase = Phase::Capturing;
            ui.position = fallback_point(win.rect);
        });
        // Keep probing and capture together on this worker. Never start a
        // second clipboard transaction while the first is still in progress.
        let backend = self.backend.clone();
        let ocr = self.ocr.clone();
        self.job = Box::pin(async move {
            let input = backend.probe_input_draft(&win)?;
            let mode = reply_mode(input.text);
            let context = capture_context(backend.as_ref(), ocr.as_deref(), &win, input.bounds).await;
            let chat = match context {
                Ok(chat) => chat,
                // Polishing needs only the editor. Failure to capture or run
                // local OCR must not block rewriting an already known draft.
                Err(_) if matches!(mode, ReplyMode::PolishDraft { .. }) => {
                    parse_context(&win.app_name, &win.title, 0, 0, &[], None)
                }
                Err(error) => return Err(error),
            };
            Ok(Action::Captured(Box::new(Session {
                window: win, chat, mode, editor_id: input.editor_id, caret: input.caret,
            })))
        });
        Ok(())
    }

    fn choose_role(&mut self, role: RelationshipRole) -> PlatformResult<()> {
        let Some(session) = &self.session else { return Ok(()) };
        if let Some(contact) = &session.chat.contact_name {
            self.roles.remember(&session.window.app_name, contact, role.clone());
            self.roles.save_to(&self.roles_path)?;
        }
        self.ui.send_modify(|ui| ui.role = role);
        self.generate()
    }

    fn generate(&mut self) -> PlatformResult<()> {
        let Some(session) = &self.session else { return Ok(()) };
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        let cancel = self.cancel.clone();
        let provider = self.config.active_provider()?.clone();
        let ui = self.ui.clone();
        ui.send_modify(|view| {
            view.phase = Phase::Streaming;
            view.can_retry = false;
            view.text.clear();
        });
        let role = ui.borrow().role.clone();
        let mut masker = self.config.privacy.pii_masking.then(PiiMasker::new);
        let prompt = match &mut masker {
            Some(m) => build_masked_prompt(&session.chat, &role, &session.mode, m),
            None => build_prompt(&session.chat, &role, &session.mode),
        };
        self.job = Box::pin(async move {
            let client = OpenAiClient::new(&provider).await?;
            let text = client.stream_chat_completion(&prompt, &cancel, |delta| {
                ui.send_modify(|view| view.text.push_str(delta));
            }).await?;
            // Placeholders can span several SSE frames. Only restore a
            // complete, successfully filtered reply.
            Ok(Action::Completed(match masker {
                Some(m) => m.unmask(&text),
                None => text,
            }))
        });
        Ok(())
    }

    fn check_target(&self, win: &ActiveWindowInfo) -> PlatformResult<()> {
        let current = self.backend.get_active_window()?;
        if (current.id, &current.app_name, &current.title) != (win.id, &win.app_name, &win.title) {
            return Err("当前窗口已切换，请重新触发".into());
        }
        Ok(())
    }

    fn accept(&mut self) -> PlatformResult<()> {
        let (reply, position) = {
            let view = self.ui.borrow();
            if view.phase != Phase::Ready || view.text.trim().is_empty() {
                return Ok(());
            }
            (view.text.clone(), view.position)
        };
        let Some(session) = self.session.take() else { return Ok(()) };
        self.clear()?;
        let result = self.apply(&session, &reply);
        if result.is_err() {
            self.ui.send_modify(|ui| ui.position = position);
        }
        result
    }

    fn apply(&self, session: &Session, reply: &str) -> PlatformResult<()> {
        self.check_target(&session.window)?;
        let original = match &session.mode {
            ReplyMode::PolishDraft { raw_draft } => Some(raw_draft.as_str()),
            ReplyMode::DirectReply { .. } => None,
        };
        // An editor can change without the top-level window changing.
        if let Some(id) = &session.editor_id {
            let current = self.backend.probe_input_draft(&session.window)?;
            if current.editor_id.as_ref() != Some(id) {
                return Err("输入框已切换，请重新触发".into());
            }
            if original.is_some_and(|draft| draft != current.text) {
                return Err("草稿已修改，请重新触发".into());
            }
        }
        // The backend compares the actual selected range immediately before
        // replacing it, including on platforms without a native editor ID.
        self.backend.apply_reply_text(&session.window, reply, original)
    }

    fn clear(&mut self) -> PlatformResult<()> {
        self.cancel.cancel();
        self.job = Box::pin(pending());
        self.session = None;
        if self.grabbed {
            self.backend.set_preview_key_grab(false)?;
            self.grabbed = false;
        }
        self.ui.send_replace(Preview::default());
        Ok(())
    }

    fn error(&mut self, message: String) {
        self.cancel.cancel();
        let mut position = self.ui.borrow().position;
        if self.ui.borrow().phase == Phase::Capturing {
            if let Some(area) = self.backend.get_monitor_work_area(position) {
                let caret = ScreenRect { x: position.x, y: position.y, ..Default::default() };
                position = compute_overlay_position(caret, OVERLAY_SIZE, area);
            }
        }
        self.ui.send_modify(|ui| {
            ui.phase = Phase::Error;
            ui.can_retry = self.grabbed && self.session.is_some();
            ui.position = position;
            ui.text = message;
        });
        self.job = Box::pin(async {
            sleep(Duration::from_secs(4)).await;
            Ok(Action::Expire)
        });
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        self.cancel.cancel();
        if self.grabbed {
            let _ = self.backend.set_preview_key_grab(false);
        }
        self.ui.send_replace(Preview::default());
    }
}

fn reply_mode(text: String) -> ReplyMode {
    // Some rich-text controls leave only a zero-width cursor placeholder.
    if text.chars().all(|c| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{feff}' | '\u{2060}' | '\u{2063}')) {
        ReplyMode::DirectReply { intent: None }
    } else {
        ReplyMode::PolishDraft { raw_draft: text }
    }
}

async fn capture_context(
    backend: &dyn PlatformBackend, ocr: Option<&LocalOcrManager>,
    win: &ActiveWindowInfo, editor: Option<ScreenRect>,
) -> PlatformResult<ChatContext> {
    let ocr = ocr.ok_or("预测回复需要本地 OCR，请安装 Tesseract 和中文语言包")?;
    let mut image = backend.capture_window_image(win)?;
    let (width, height) = image.dimensions();
    let editor = editor.map(|r| {
        let px = |v: i32| (f64::from(v) * win.scale_factor).round() as i32;
        let x = r.x.saturating_sub(win.rect.x);
        let y = r.y.saturating_sub(win.rect.y);
        Rect::new(px(x), px(y), px(x.saturating_add_unsigned(r.width)),
            px(y.saturating_add_unsigned(r.height)))
    });
    let area = if is_email_window(&win.app_name, &win.title) {
        if let Some(editor) = editor {
            ChatArea::mask_editor(&mut image, editor);
        }
        None
    } else {
        Some(ChatArea::mask(&mut image, editor))
    };
    let boxes = ocr.recognize_at_scale(image, win.scale_factor).await?;
    Ok(parse_context(&win.app_name, &win.title, width, height, &boxes, area))
}

fn fallback_point(rect: ScreenRect) -> ScreenPoint {
    ScreenPoint {
        x: rect.x.saturating_add((f64::from(rect.width) * 0.36) as i32),
        y: rect.y.saturating_add_unsigned(rect.height.saturating_sub(48)),
    }
}

fn overlay_position(
    backend: &dyn PlatformBackend,
    win: &ActiveWindowInfo,
    native: Option<ScreenRect>,
    anchor: Option<ScreenPoint>,
) -> ScreenPoint {
    let caret = native.or_else(|| backend.query_native_caret(win)).unwrap_or_else(|| {
        let point = anchor.filter(|p| p.x >= 0 && p.y > 0)
            .and_then(|p| win.to_screen(p))
            .unwrap_or_else(|| fallback_point(win.rect));
        ScreenRect { x: point.x, y: point.y, width: 1, height: 0 }
    });
    let area = backend.get_monitor_work_area(ScreenPoint { x: caret.x, y: caret.y })
        .unwrap_or(win.rect);
    compute_overlay_position(caret, OVERLAY_SIZE, area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use retalk_platform::MockPlatformBackend;

    #[test]
    fn only_the_editor_text_selects_the_mode_without_a_length_cutoff() {
        for text in ["", "  \t\n", "\u{200b} \u{feff}", "\u{2063}"] {
            assert_eq!(reply_mode(text.into()), ReplyMode::DirectReply { intent: None });
        }
        for text in ["明天讨论下方案，".into(), "发送".into(), "  长草稿\n".repeat(10000)] {
            assert_eq!(reply_mode(text.clone()), ReplyMode::PolishDraft { raw_draft: text });
        }
    }

    #[test]
    fn positions_native_ocr_and_fallback_on_a_scaled_negative_monitor() {
        let backend = MockPlatformBackend::new();
        let mut win = backend.get_active_window().unwrap();
        win.rect = ScreenRect { x: -1200, y: 60, width: 800, height: 600 };
        win.scale_factor = 1.5;
        backend.set_monitor_work_area(Some(ScreenRect { x: -1280, y: 0, width: 1280, height: 720 }));
        let anchor = Some(ScreenPoint { x: 150, y: 180 });
        backend.set_native_caret(Some(ScreenRect { x: -900, y: 110, width: 1, height: 18 }));
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -900, y: 136 });
        backend.set_native_caret(None);
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -1100, y: 188 });
        backend.set_monitor_work_area(None);
        assert_eq!(overlay_position(&backend, &win, None, None), ScreenPoint { x: -912, y: 400 });
        win.scale_factor = 0.0;
        assert_eq!(overlay_position(&backend, &win, None, anchor), ScreenPoint { x: -912, y: 400 });
    }
}
