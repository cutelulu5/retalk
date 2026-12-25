//! Contracts for the desktop backends. All screen coordinates are logical pixels.
#![deny(unsafe_code)]

pub mod hotkey;
#[cfg(any(target_os = "linux", target_os = "windows", test))]
mod input;
pub mod mock;
pub mod positioning;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
#[allow(unsafe_code)] // Win32 bindings. The X11 implementation is entirely safe Rust.
mod windows;

pub use hotkey::{HotkeyKey, HotkeySpec};
pub use image::RgbaImage;
pub use mock::MockPlatformBackend;
pub use positioning::compute_overlay_position;
pub use retalk_core::ScreenPoint;
use std::{error::Error, sync::mpsc::Sender};

pub type PlatformResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlatformEvent {
    TriggerHotkey,
    PreviewAccept,
    PreviewCancel,
    PreviewRegenerate,
    /// Reserved for an optional role-switch shortcut.
    PreviewSwitchRole,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl ScreenRect {
    /// Convert a native desktop rectangle once, including its signed origin.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn logical(self, scale: f64) -> Self {
        Self {
            x: (f64::from(self.x) / scale).round() as i32,
            y: (f64::from(self.y) / scale).round() as i32,
            width: (f64::from(self.width) / scale).round() as u32,
            height: (f64::from(self.height) / scale).round() as u32,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActiveWindowInfo {
    /// An opaque HWND or XID, valid only while this window still exists.
    pub id: u64,
    pub title: String,
    pub app_name: String,
    pub rect: ScreenRect,
    pub scale_factor: f64,
}

impl ActiveWindowInfo {
    /// Translate an OCR point once. Monitors left of the primary can have x < 0.
    pub fn to_screen(&self, point: ScreenPoint) -> Option<ScreenPoint> {
        if !self.scale_factor.is_finite() || self.scale_factor <= 0.0 {
            return None;
        }
        let logical = |p: i32| (f64::from(p) / self.scale_factor).round() as i32;
        Some(ScreenPoint {
            x: self.rect.x.checked_add(logical(point.x))?,
            y: self.rect.y.checked_add(logical(point.y))?,
        })
    }
}

/// Text and optional native metadata from the currently focused editor.
/// No Debug implementation: the text can contain a private draft.
#[derive(Default)]
pub struct InputSnapshot {
    pub text: String,
    pub editor_id: Option<String>,
    pub bounds: Option<ScreenRect>,
    pub caret: Option<ScreenRect>,
}

/// Implementations must recheck the foreground window before editing text.
pub trait PlatformBackend: Send + Sync {
    /// Return after the background listener has registered the global trigger.
    /// Dropping the backend releases its registrations and stops the listener.
    fn start_event_loop(&self, trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<()>;
    fn get_active_window(&self) -> PlatformResult<ActiveWindowInfo>;
    /// Return physical pixels entirely in memory.
    fn capture_window_image(&self, win: &ActiveWindowInfo) -> PlatformResult<RgbaImage>;
    fn query_native_caret(&self, win: &ActiveWindowInfo) -> Option<ScreenRect>;
    /// Usable bounds of the monitor nearest the logical desktop point.
    fn get_monitor_work_area(&self, point: ScreenPoint) -> Option<ScreenRect>;
    /// Synchronously enable or release preview-only Tab, Esc and Ctrl+R.
    fn set_preview_key_grab(&self, enabled: bool) -> PlatformResult<()>;
    /// Read both sides of the caret. An empty text is a valid result.
    fn probe_input_draft(&self, win: &ActiveWindowInfo) -> PlatformResult<InputSnapshot>;
    /// Paste directly, or verify and replace exactly the supplied original.
    /// Both probing and insertion must restore the previous clipboard.
    fn apply_reply_text(
        &self,
        win: &ActiveWindowInfo,
        text: &str,
        original: Option<&str>,
    ) -> PlatformResult<()>;

    /// A user can move between editors inside a single chat window. Check
    /// the native identity when available. Backends with a native write API
    /// can target the same editor directly without probing it twice.
    fn apply_reply_in_editor(
        &self,
        win: &ActiveWindowInfo,
        editor_id: Option<&str>,
        text: &str,
        original: Option<&str>,
    ) -> PlatformResult<()> {
        if let Some(id) = editor_id {
            let current = self.probe_input_draft(win)?;
            if current.editor_id.as_deref() != Some(id) {
                return Err("输入框已切换，请重新触发".into());
            }
            if original.is_some_and(|draft| draft != current.text) {
                return Err("草稿已修改，请重新触发".into());
            }
        }
        self.apply_reply_text(win, text, original)
    }
}

/// Connect to the native desktop. Tests can construct [MockPlatformBackend] directly.
pub fn create_backend() -> PlatformResult<Box<dyn PlatformBackend>> {
    #[cfg(target_os = "linux")]
    {
        Ok(Box::new(linux::LinuxBackend::new()?))
    }
    #[cfg(target_os = "windows")]
    {
        Ok(Box::new(windows::WindowsBackend::default()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Err("ReTalk requires X11 on Linux or Win32 on Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn scales_physical_desktop_origin_and_size() {
        let rect = ScreenRect { x: -150, y: 300, width: 150, height: 225 };
        assert_eq!(rect.logical(1.5), ScreenRect { x: -100, y: 200, width: 100, height: 150 });
    }

    #[test]
    fn scales_the_physical_offset_before_adding_the_signed_desktop_origin() {
        let mut win = ActiveWindowInfo {
            id: 4,
            title: String::new(),
            app_name: String::new(),
            rect: ScreenRect {
                x: -1280,
                y: 50,
                width: 800,
                height: 600,
            },
            scale_factor: 1.5,
        };
        let point = ScreenPoint { x: 151, y: 90 };
        assert_eq!(win.to_screen(point), Some(ScreenPoint { x: -1179, y: 110 }));
        win.scale_factor = 0.0;
        assert_eq!(win.to_screen(point), None);
    }
}
