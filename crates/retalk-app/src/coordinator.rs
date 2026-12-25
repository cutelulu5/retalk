//! A single owner serializes native input transactions, OCR and generation.
//! Only the current future is polled. Replacing it also drops its HTTP body or
//! the OCR manager's frame guard, so late results cannot revive a preview.

mod capture;
mod generation;

use capture::overlay_position;
use retalk_core::{
    config::{AppConfig, RoleMemory},
    llm::CancellationToken,
    ocr::LocalOcrManager,
    profiles::{Contact, ContactBook, ProfileSkip},
    ChatContext, RelationshipRole, ReplyMode, ScreenPoint,
};
use retalk_platform::{
    compute_overlay_position, ActiveWindowInfo, HotkeySpec, PlatformBackend, PlatformEvent, PlatformResult,
    ScreenRect,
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
    pub work_area: Option<ScreenRect>,
    pub polish: bool,
    pub contact: String,
    pub profile_status: String,
    pub profile_active: bool,
    pub role: RelationshipRole,
    pub identities: Vec<(String, String)>,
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
        let ocr = ocr.into();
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
            ocr: ocr.map(Arc::new),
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
    contact: Result<Contact, ProfileSkip>,
    observed: bool,
    profile_id: Option<i64>,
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
                let role = contact
                    .and_then(|name| {
                        self.roles.lookup(&self.config.profiles.role_app(&session.window.app_name), name)
                    })
                    .filter(|r| self.config.has_role(r))
                    .unwrap_or(&self.config.default_role)
                    .clone();
                let anchor = (session.chat.x_main_left > 0).then_some(session.chat.input_anchor);
                let position =
                    overlay_position(self.backend.as_ref(), &session.window, session.caret, anchor);
                let work_area = self.backend.get_monitor_work_area(position);
                self.backend.set_preview_key_grab(true)?;
                self.grabbed = true;
                self.ui.send_modify(|ui| {
                    ui.position = position;
                    ui.work_area = work_area;
                    ui.polish = session.polish();
                    ui.contact = contact.unwrap_or_default().to_owned();
                    ui.role = role;
                    ui.identities =
                        self.config.identities.iter().map(|i| (i.id.clone(), i.name.clone())).collect();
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
                let mut roles = ROLES.to_vec();
                roles.extend(self.config.identities.iter().map(|i| RelationshipRole::Named(i.id.clone())));
                let next = roles.iter().position(|r| r == &current).map_or(0, |i| (i + 1) % roles.len());
                self.choose_role(roles[next].clone())?;
            }
            Action::Choose(role) => self.choose_role(role)?,
            Action::Stop => unreachable!(),
        }
        Ok(())
    }

    fn choose_role(&mut self, role: RelationshipRole) -> PlatformResult<()> {
        let Some(session) = &self.session else { return Ok(()) };
        if let Some(contact) = &session.chat.contact_name {
            self.roles.remember(
                &self.config.profiles.role_app(&session.window.app_name),
                contact,
                role.clone(),
            );
            self.roles.save_to(&self.roles_path)?;
        }
        self.ui.send_modify(|ui| ui.role = role);
        self.generate()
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
        } else if let Some(id) = session.profile_id {
            // This is an exclusion, never an observation of a sent message.
            let _ = ContactBook::beside(&self.roles_path).exclude_inserted(id, &reply);
        }
        result
    }

    fn apply(&self, session: &Session, reply: &str) -> PlatformResult<()> {
        self.check_target(&session.window)?;
        let original = match &session.mode {
            ReplyMode::PolishDraft { raw_draft } => Some(raw_draft.as_str()),
            ReplyMode::DirectReply { .. } => None,
        };
        self.backend.apply_reply_in_editor(
            &session.window, session.editor_id.as_deref(), reply, original,
        )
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
