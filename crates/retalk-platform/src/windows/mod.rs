//! Win32 desktop backend. Windows and GDI use physical pixels within a
//! per-monitor-aware thread scope. Public rectangles stay in logical pixels.
mod accessibility;
mod capture;
mod clipboard;
mod editor;
mod events;
mod input;

use crate::{
    input::Edit, ActiveWindowInfo, HotkeySpec, InputSnapshot, PlatformBackend, PlatformEvent, PlatformResult, RgbaImage,
    ScreenPoint, ScreenRect,
};
use editor::Editor;
use ::windows::{
    core::PWSTR,
    Win32::{
        Foundation::{CloseHandle, HWND, POINT, RECT},
        Graphics::{
            Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow,
                MONITORINFO, MONITOR_DEFAULTTONEAREST,
            },
        },
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::{
            HiDpi::{
                GetDpiForMonitor, GetDpiForWindow, SetThreadDpiAwarenessContext,
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
            },
            WindowsAndMessaging::{
                GetForegroundWindow, GetGUIThreadInfo, GetWindowRect, GetWindowTextLengthW,
                GetWindowTextW, GetWindowThreadProcessId, GUITHREADINFO,
            },
        },
    },
};
use std::{mem::size_of, sync::{mpsc::Sender, Mutex}};

#[derive(Default)]
pub(super) struct WindowsBackend {
    events: Mutex<Option<events::Listener>>,
    editing: Mutex<()>,
}

struct DpiScope(DPI_AWARENESS_CONTEXT);

impl DpiScope {
    fn enter() -> Self {
        // SAFETY: This documented context affects only the calling thread.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for DpiScope {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: Restore the context returned on this same thread.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}

fn foreground() -> PlatformResult<HWND> {
    // SAFETY: No arguments. The returned window is borrowed from the OS.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("no foreground window".into());
    }
    Ok(hwnd)
}

fn check_window(win: &ActiveWindowInfo) -> PlatformResult<HWND> {
    let hwnd = foreground()?;
    if hwnd.0 as usize as u64 != win.id {
        return Err("当前窗口已切换，请重新触发".into());
    }
    Ok(hwnd)
}

fn gui_thread(hwnd: HWND) -> PlatformResult<GUITHREADINFO> {
    let mut pid = 0;
    // SAFETY: pid is valid output storage. Never send editor messages into
    // this process, where Windows would not marshal the data across processes.
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if thread_id == 0 || pid == std::process::id() {
        return Err("请先将光标放在聊天输入框".into());
    }
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The struct is initialized and sized according to the Win32 ABI.
    unsafe { GetGUIThreadInfo(thread_id, &mut info)? };
    Ok(info)
}

fn scale(hwnd: HWND) -> f64 {
    // SAFETY: GetDpiForWindow returns zero for an invalid or closed window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
}

fn screen_rect(r: RECT) -> ScreenRect {
    ScreenRect {
        x: r.left, y: r.top,
        width: r.right.saturating_sub(r.left).max(0) as u32,
        height: r.bottom.saturating_sub(r.top).max(0) as u32,
    }
}

fn window_bounds(hwnd: HWND) -> PlatformResult<RECT> {
    let mut rect = RECT::default();
    // SAFETY: rect is writable for exactly one RECT, for the duration of this call.
    unsafe { GetWindowRect(hwnd, &mut rect)? };
    Ok(rect)
}

fn frame_bounds(hwnd: HWND) -> PlatformResult<RECT> {
    let mut rect = RECT::default();
    // SAFETY: DWMWA_EXTENDED_FRAME_BOUNDS writes one RECT, with its exact size supplied.
    let dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    if dwm.is_ok() && rect.right > rect.left && rect.bottom > rect.top {
        Ok(rect)
    } else {
        window_bounds(hwnd)
    }
}

fn process_name(hwnd: HWND) -> PlatformResult<String> {
    let mut pid = 0;
    // SAFETY: pid is a valid out-parameter and the HWND is borrowed.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    // SAFETY: Request only process-name query access, without handle inheritance.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)? };
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: len is the writable capacity in UTF-16 units. The handle is
    // owned here and closed exactly once, even if querying the path fails.
    let result = unsafe {
        let result = QueryFullProcessImageNameW(
            process, PROCESS_NAME_FORMAT(0), PWSTR(buffer.as_mut_ptr()), &mut len,
        );
        let _ = CloseHandle(process);
        result
    };
    result?;
    let path = String::from_utf16_lossy(&buffer[..len as usize]);
    Ok(path.rsplit(['\\', '/']).next().unwrap_or_default().to_owned())
}

impl PlatformBackend for WindowsBackend {
    fn start_event_loop(&self, trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<()> {
        let mut listener = self.events.lock().map_err(|_| "Win32 listener poisoned")?;
        if listener.is_some() {
            return Err("event loop already started".into());
        }
        *listener = Some(events::Listener::start(trigger, tx)?);
        Ok(())
    }

    fn get_active_window(&self) -> PlatformResult<ActiveWindowInfo> {
        let _dpi = DpiScope::enter();
        let hwnd = foreground()?;
        // SAFETY: Both functions accept a borrowed HWND. GetWindowTextW uses the
        // actual slice length if the title changes between the calls.
        let length = unsafe { GetWindowTextLengthW(hwnd) }.clamp(0, 32767);
        let mut title = vec![0u16; length as usize + 1];
        // SAFETY: The buffer includes room for the trailing NUL.
        let count = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
        let scale_factor = scale(hwnd);
        Ok(ActiveWindowInfo {
            id: hwnd.0 as usize as u64,
            title: String::from_utf16_lossy(&title[..count]),
            app_name: process_name(hwnd)?,
            rect: screen_rect(frame_bounds(hwnd)?).logical(scale_factor),
            scale_factor,
        })
    }

    fn capture_window_image(&self, win: &ActiveWindowInfo) -> PlatformResult<RgbaImage> {
        let _dpi = DpiScope::enter();
        capture::capture(check_window(win)?)
    }

    fn query_native_caret(&self, win: &ActiveWindowInfo) -> Option<ScreenRect> {
        let _dpi = DpiScope::enter();
        let hwnd = check_window(win).ok()?;
        let info = gui_thread(hwnd).ok()?;
        if info.hwndCaret.0.is_null() || info.rcCaret.bottom <= info.rcCaret.top {
            return None;
        }
        let mut point = POINT { x: info.rcCaret.left, y: info.rcCaret.top };
        // SAFETY: rcCaret is relative to hwndCaret, which may be a child of hwnd.
        if !unsafe { ClientToScreen(info.hwndCaret, &mut point) }.as_bool() {
            return None;
        }
        let rect = ScreenRect { x: point.x, y: point.y, ..screen_rect(info.rcCaret) };
        Some(rect.logical(scale(hwnd)))
    }

    fn get_monitor_work_area(&self, point: ScreenPoint) -> Option<ScreenRect> {
        let _dpi = DpiScope::enter();
        let active = foreground().ok();
        let mut factor = active.map(scale).unwrap_or(1.0);
        let native = POINT {
            x: (f64::from(point.x) * factor).round() as i32,
            y: (f64::from(point.y) * factor).round() as i32,
        };
        // SAFETY: MonitorFromPoint takes a POINT by value. MONITORINFO is
        // initialized with the version size required by GetMonitorInfoW.
        let monitor = unsafe { MonitorFromPoint(native, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: monitor was obtained from the OS and info is writable.
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return None;
        }
        // SAFETY: A borrowed HWND and a valid monitor fallback flag.
        if active.map(|w| unsafe { MonitorFromWindow(w, MONITOR_DEFAULTTONEAREST) }) != Some(monitor) {
            let (mut x, mut y) = (0, 0);
            // SAFETY: Both outputs are valid distinct u32s.
            if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok() && x > 0 {
                factor = f64::from(x) / 96.0;
            }
        }
        Some(screen_rect(info.rcWork).logical(factor))
    }

    fn set_preview_key_grab(&self, enabled: bool) -> PlatformResult<()> {
        let mut events = self.events.lock().map_err(|_| "Win32 listener poisoned")?;
        match events.as_mut() {
            Some(listener) => listener.preview(enabled),
            None if !enabled => Ok(()),
            None => Err("event loop not started".into()),
        }
    }

    fn probe_input_draft(&self, win: &ActiveWindowInfo) -> PlatformResult<InputSnapshot> {
        let _dpi = DpiScope::enter();
        let editor = Editor::focused(win)?;
        let details = editor.details(win.scale_factor, true)?;
        let editor_id = Some(editor.id(&details));
        let text = if editor.native() {
            editor.read()?
        } else if let Some(value) = details.text {
            value
        } else {
            let selection = editor.selection();
            let result = self.edit(win, editor, Edit::Probe);
            if let Some(range) = selection {
                editor.restore_selection(win, range)?;
            }
            result?.unwrap_or_default()
        };
        editor.check(win)?;
        Ok(InputSnapshot {
            text,
            editor_id,
            bounds: details.bounds.or_else(|| editor.bounds(win.scale_factor)),
            caret: self.query_native_caret(win),
        })
    }

    fn apply_reply_text(
        &self,
        win: &ActiveWindowInfo,
        text: &str,
        original: Option<&str>,
    ) -> PlatformResult<()> {
        self.apply_reply_in_editor(win, None, text, original)
    }

    fn apply_reply_in_editor(
        &self, win: &ActiveWindowInfo, editor_id: Option<&str>, text: &str, original: Option<&str>,
    ) -> PlatformResult<()> {
        let _dpi = DpiScope::enter();
        let editor = Editor::focused(win)?;
        let details = editor.details(win.scale_factor, false)?;
        if editor_id.is_some_and(|id| id != editor.id(&details)) {
            return Err("输入框已切换，请重新触发".into());
        }
        if editor.native() {
            editor.apply(win, text, original)
        } else {
            self.edit(win, editor, Edit::Paste { text, original }).map(|_| ())
        }
    }
}
