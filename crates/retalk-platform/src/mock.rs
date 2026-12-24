//! In-memory desktop for integration tests. No display server or OS input is used.
use crate::{
    ActiveWindowInfo, HotkeySpec, InputSnapshot, PlatformBackend, PlatformEvent, PlatformResult, RgbaImage,
    ScreenPoint, ScreenRect,
};
use std::sync::{mpsc::Sender, Mutex, MutexGuard};

pub struct MockPlatformBackend {
    state: Mutex<State>,
}

struct State {
    window: ActiveWindowInfo,
    image: RgbaImage,
    caret: Option<ScreenRect>,
    work_area: Option<ScreenRect>,
    draft: String,
    editor_id: Option<String>,
    events: Option<(HotkeySpec, Sender<PlatformEvent>)>,
    preview: bool,
}

impl State {
    fn check(&self, win: &ActiveWindowInfo) -> PlatformResult<()> {
        if self.window.id != win.id {
            return Err("foreground window changed".into());
        }
        Ok(())
    }
}

impl Default for MockPlatformBackend {
    fn default() -> Self {
        let rect = ScreenRect { x: 0, y: 0, width: 640, height: 480 };
        Self {
            state: Mutex::new(State {
                window: ActiveWindowInfo {
                    id: 1,
                    title: "Chat".into(),
                    app_name: "Mock".into(),
                    rect,
                    scale_factor: 1.0,
                },
                image: RgbaImage::new(rect.width, rect.height),
                caret: None,
                work_area: Some(rect),
                draft: String::new(),
                editor_id: None,
                events: None,
                preview: false,
            }),
        }
    }
}

impl MockPlatformBackend {
    pub fn new() -> Self {
        Self::default()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("mock desktop lock poisoned")
    }

    pub fn set_active_window(&self, window: ActiveWindowInfo) {
        self.state().window = window;
    }

    pub fn set_window_image(&self, image: RgbaImage) {
        self.state().image = image;
    }

    pub fn set_native_caret(&self, caret: Option<ScreenRect>) {
        self.state().caret = caret;
    }

    pub fn set_monitor_work_area(&self, area: Option<ScreenRect>) {
        self.state().work_area = area;
    }

    pub fn set_draft(&self, text: impl Into<String>) {
        self.state().draft = text.into();
    }

    pub fn set_editor_id(&self, id: impl Into<String>) {
        self.state().editor_id = Some(id.into());
    }

    pub fn draft(&self) -> String {
        self.state().draft.clone()
    }

    pub fn preview_key_grabbed(&self) -> bool {
        self.state().preview
    }

    pub fn trigger(&self) -> Option<HotkeySpec> {
        self.state().events.as_ref().map(|(trigger, _)| *trigger)
    }

    /// Returns false when the key would have been passed to the focused app.
    pub fn emit(&self, event: PlatformEvent) -> PlatformResult<bool> {
        let state = self.state();
        let (_, tx) = state.events.as_ref().ok_or("event loop not started")?;
        if event != PlatformEvent::TriggerHotkey && !state.preview {
            return Ok(false);
        }
        tx.send(event)?;
        Ok(true)
    }
}

impl PlatformBackend for MockPlatformBackend {
    fn start_event_loop(&self, trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<()> {
        let mut state = self.state();
        if state.events.is_some() {
            return Err("event loop already started".into());
        }
        state.events = Some((trigger, tx));
        Ok(())
    }

    fn get_active_window(&self) -> PlatformResult<ActiveWindowInfo> {
        Ok(self.state().window.clone())
    }

    fn capture_window_image(&self, win: &ActiveWindowInfo) -> PlatformResult<RgbaImage> {
        let state = self.state();
        state.check(win)?;
        Ok(state.image.clone())
    }

    fn query_native_caret(&self, win: &ActiveWindowInfo) -> Option<ScreenRect> {
        let state = self.state();
        state.check(win).ok()?;
        state.caret
    }

    fn get_monitor_work_area(&self, _point: ScreenPoint) -> Option<ScreenRect> {
        self.state().work_area
    }

    fn set_preview_key_grab(&self, enabled: bool) -> PlatformResult<()> {
        let mut state = self.state();
        if enabled && state.events.is_none() {
            return Err("event loop not started".into());
        }
        state.preview = enabled;
        Ok(())
    }

    fn probe_input_draft(&self, win: &ActiveWindowInfo) -> PlatformResult<InputSnapshot> {
        let state = self.state();
        state.check(win)?;
        Ok(InputSnapshot {
            text: state.draft.clone(),
            editor_id: state.editor_id.clone(),
            ..Default::default()
        })
    }

    fn apply_reply_text(
        &self,
        win: &ActiveWindowInfo,
        text: &str,
        original: Option<&str>,
    ) -> PlatformResult<()> {
        let mut state = self.state();
        state.check(win)?;
        if let Some(original) = original {
            if state.draft != original {
                return Err("草稿已修改，请重新触发".into());
            }
            state.draft.clear();
        }
        state.draft.push_str(text);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn only_intercepts_preview_keys_while_enabled() {
        let mock = MockPlatformBackend::new();
        let trigger = HotkeySpec::parse("Alt+R").unwrap();
        let (tx, rx) = mpsc::channel();
        assert!(mock.set_preview_key_grab(true).is_err());
        mock.start_event_loop(trigger, tx.clone()).unwrap();
        assert_eq!(mock.trigger(), Some(trigger));
        assert!(mock.start_event_loop(trigger, tx).is_err());
        assert!(mock.emit(PlatformEvent::TriggerHotkey).unwrap());
        assert_eq!(rx.try_recv().unwrap(), PlatformEvent::TriggerHotkey);
        for enabled in [false, true, false] {
            mock.set_preview_key_grab(enabled).unwrap();
            assert_eq!(mock.preview_key_grabbed(), enabled);
            for event in [
                PlatformEvent::PreviewCancel,
                PlatformEvent::PreviewAccept,
                PlatformEvent::PreviewRegenerate,
                PlatformEvent::PreviewSwitchRole,
            ] {
                assert_eq!(mock.emit(event).unwrap(), enabled);
                assert_eq!(rx.try_recv().ok(), enabled.then_some(event));
            }
        }
    }

    #[test]
    fn probes_inserts_replaces_and_rejects_stale_windows() {
        let mock = MockPlatformBackend::new();
        let win = mock.get_active_window().unwrap();
        assert_eq!(mock.probe_input_draft(&win).unwrap().text, "");
        mock.set_draft(" 原稿");
        assert_eq!(mock.probe_input_draft(&win).unwrap().text, " 原稿");
        mock.apply_reply_text(&win, "。", None).unwrap();
        assert_eq!(mock.draft(), " 原稿。");
        mock.apply_reply_text(&win, "回复", Some(" 原稿。")).unwrap();
        mock.set_active_window(ActiveWindowInfo { id: 2, ..win.clone() });
        assert!(mock.apply_reply_text(&win, "wrong window", Some("回复")).is_err());
        assert!(mock.probe_input_draft(&win).is_err());
        assert!(mock.capture_window_image(&win).is_err());
        assert_eq!(mock.draft(), "回复");
    }

    #[test]
    fn returns_configured_geometry_and_pixels_through_trait_object() {
        let mock = MockPlatformBackend::new();
        let win = mock.get_active_window().unwrap();
        let image = RgbaImage::from_raw(1, 1, vec![5, 6, 7, 255]).unwrap();
        mock.set_window_image(image.clone());
        mock.set_native_caret(Some(win.rect));
        mock.set_monitor_work_area(None);
        let backend: &dyn PlatformBackend = &mock;
        assert_eq!(backend.capture_window_image(&win).unwrap(), image);
        assert_eq!(backend.query_native_caret(&win), Some(win.rect));
        assert_eq!(backend.get_monitor_work_area(ScreenPoint::default()), None);
    }
}
