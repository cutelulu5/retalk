//! Use the Win32 text interface for Edit and RichEdit controls. Clients with
//! custom rendering still use the keyboard fallback, bound to the same HWND.
use super::{accessibility, check_window, gui_thread, screen_rect, window_bounds};
use crate::{ActiveWindowInfo, PlatformResult, ScreenRect};
use ::windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::{
        Controls::{EM_GETLIMITTEXT, EM_GETPASSWORDCHAR, EM_GETSEL, EM_REPLACESEL, EM_SETSEL},
        WindowsAndMessaging::{
            GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, IsChild, SendMessageTimeoutW,
            ES_PASSWORD, ES_READONLY, GWL_STYLE, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, WM_GETTEXT,
            WM_GETTEXTLENGTH, WM_NULL,
        },
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Plain,
    Rich,
    Custom,
}

fn kind(class: &str) -> Kind {
    match class.to_ascii_lowercase().as_str() {
        "edit" => Kind::Plain,
        "richedit" | "richedit20a" | "richedit20w" | "richedit50w" | "richeditd2dpt" => Kind::Rich,
        _ => Kind::Custom,
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Editor {
    focus: HWND,
    pid: u32,
    kind: Kind,
}

impl Editor {
    pub fn focused(win: &ActiveWindowInfo) -> PlatformResult<Self> {
        let root = check_window(win)?;
        let focus = gui_thread(root)?.hwndFocus;
        // SAFETY: All HWNDs are borrowed. IsChild also checks descendants.
        if focus.0.is_null() || (focus != root && !unsafe { IsChild(root, focus) }.as_bool()) {
            return Err("请先将光标放在聊天输入框".into());
        }
        let mut pid = 0;
        let mut class = [0u16; 256];
        // SAFETY: Both output buffers are writable and live for their calls.
        let len = unsafe {
            GetWindowThreadProcessId(focus, Some(&mut pid));
            GetClassNameW(focus, &mut class)
        };
        if pid == 0 || pid == std::process::id() || len <= 0 {
            return Err("无法确认当前输入框，请重新触发".into());
        }
        let kind = kind(&String::from_utf16_lossy(&class[..len as usize]));
        let editor = Self { focus, pid, kind };
        editor.check_access()?;
        Ok(editor)
    }

    fn check_access(self) -> PlatformResult<()> {
        if self.native() {
            // SAFETY: Reading style bits from a borrowed control handle.
            let style = unsafe { GetWindowLongW(self.focus, GWL_STYLE) };
            if style & ES_PASSWORD != 0 || self.message(EM_GETPASSWORDCHAR, 0, 0)? != 0 {
                return Err("密码输入框已跳过".into());
            }
            if style & ES_READONLY != 0 {
                return Err("当前输入框只读".into());
            }
        }
        Ok(())
    }

    pub fn details(self, scale: f64, read_text: bool) -> PlatformResult<accessibility::Details> {
        if self.kind == Kind::Custom {
            accessibility::focused(self.pid, scale, read_text)
        } else {
            Ok(accessibility::Details::default())
        }
    }

    pub fn id(self, details: &accessibility::Details) -> String {
        format!("win32:{}:{:p}:{:?}", self.pid, self.focus.0, details.id)
    }

    pub fn check(self, win: &ActiveWindowInfo) -> PlatformResult<()> {
        if self != Self::focused(win)? {
            return Err("输入框已切换，请重新触发".into());
        }
        Ok(())
    }

    pub fn native(self) -> bool {
        self.kind != Kind::Custom
    }

    pub fn bounds(self, factor: f64) -> Option<ScreenRect> {
        // For e.g. Chromium, hwndFocus can cover the entire application.
        if self.kind == Kind::Custom {
            return None;
        }
        Some(screen_rect(window_bounds(self.focus).ok()?).logical(factor))
    }

    fn message(self, msg: u32, w: usize, l: isize) -> PlatformResult<usize> {
        self.message_with_timeout(msg, w, l, 500)
    }

    fn message_with_timeout(self, msg: u32, w: usize, l: isize, timeout: u32) -> PlatformResult<usize> {
        let mut value = 0;
        // SAFETY: Only system messages below WM_USER with Win32 marshalling
        // are used here. The callers keep text buffers alive for the call.
        let ok = unsafe {
            SendMessageTimeoutW(
                self.focus,
                msg,
                WPARAM(w),
                LPARAM(l),
                SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                timeout,
                Some(&mut value),
            )
        };
        if ok.0 == 0 {
            return Err("输入框未响应或访问受限，请重新触发".into());
        }
        Ok(value)
    }

    // SendInput returns when keystrokes are queued. A busy UI thread may
    // still be in the Ctrl+V handler long after the initial dispatch delay.
    // Give that thread a chance to finish before restoring the old clipboard.
    pub fn wait_for_paste(self) -> PlatformResult<()> {
        self.message_with_timeout(WM_NULL, 0, 0, 2000)
            .map(|_| ())
            .map_err(|_| "输入框未响应，请核对粘贴的内容".into())
    }

    // Some subclassed controls move one character on Left
    // instead of collapsing to the start of a selection. Preserve the native
    // range if the control actually implements the standard edit messages.
    pub fn selection(self) -> Option<(usize, isize)> {
        if self.kind == Kind::Custom && self.message(EM_GETLIMITTEXT, 0, 0).ok()? == 0 {
            return None;
        }
        let range = self.message(EM_GETSEL, 0, 0).ok()?;
        if range >= u32::MAX as usize {
            return None;
        }
        Some((range & 0xffff, (range >> 16) as isize))
    }

    pub fn restore_selection(
        self,
        win: &ActiveWindowInfo,
        (start, end): (usize, isize),
    ) -> PlatformResult<()> {
        self.check(win)?;
        self.message(EM_SETSEL, start, end)?;
        Ok(())
    }

    pub fn read(self) -> PlatformResult<String> {
        let len = self.message(WM_GETTEXTLENGTH, 0, 0)?;
        if len > 8 * 1024 * 1024 {
            return Err("草稿过长，无法安全读取".into());
        }
        // One extra unit makes growth between the two calls detectable.
        let mut buf = vec![0u16; len + 2];
        let count = self.message(WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)?;
        if count != len {
            return Err("读取草稿时内容已变化，请重新触发".into());
        }
        let text = String::from_utf16(&buf[..count])?;
        // An embedded object (such as an image or file) cannot round-trip
        // through a text-only prompt. Never replace it with its placeholder.
        if self.kind == Kind::Rich && text.contains('\u{fffc}') {
            return Err("草稿含非文字对象，请先移除附件后再试".into());
        }
        Ok(text)
    }

    pub fn apply(self, win: &ActiveWindowInfo, text: &str, original: Option<&str>) -> PlatformResult<()> {
        if text.is_empty() || text.contains('\0') {
            return Err("回复正文无效".into());
        }
        let mut value: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().collect();
        let limit = self.message(EM_GETLIMITTEXT, 0, 0)?;
        let current = self.read()?;
        if original.is_some_and(|s| s != current) {
            return Err("草稿已修改，请重新触发".into());
        }
        let retained = if original.is_some() { 0 } else { current.encode_utf16().count() };
        if limit != 0 && retained + value.len() > limit {
            return Err("回复超过输入框长度限制".into());
        }
        value.push(0);
        self.check(win)?;
        self.replace(&value, original.is_some())
    }

    fn replace(self, value: &[u16], select_all: bool) -> PlatformResult<()> {
        if value.last() != Some(&0) {
            return Err("回复正文无效".into());
        }
        if select_all {
            self.message(EM_SETSEL, 0, -1)?;
        }
        // One undoable operation. No clipboard swap, Delete or Enter.
        self.message(EM_REPLACESEL, 1, value.as_ptr() as isize)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::FreeLibrary,
            System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
            UI::{
                Controls::EM_UNDO,
                WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, ES_MULTILINE, HWND_MESSAGE, WINDOW_EX_STYLE,
                    WINDOW_STYLE, WS_CHILD,
                },
            },
        },
    };

    #[test]
    fn recognize_only_known_win32_editor_classes() {
        assert!(kind("EDIT") == Kind::Plain);
        for class in ["RichEdit20W", "RichEdit50W", "RICHEDITD2DPT"] {
            assert!(kind(class) == Kind::Rich);
        }
        for class in ["Chrome_RenderWidgetHostHWND", "QtWindow", "MyEdit"] {
            assert!(kind(class) == Kind::Custom);
        }
    }

    // Real controls on this thread, never visible or focused. No keystrokes,
    // clipboard, foreground-window access or user credentials are needed.
    fn hidden_editor(class: PCWSTR, kind: Kind, style: i32, test: impl FnOnce(Editor)) {
        // SAFETY: Both classes are system controls and both strings are
        // static. The window and all synchronous calls stay on this thread.
        let focus = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("周五\r\n确认预算🙂"),
                WS_CHILD | WINDOW_STYLE(style as u32),
                0,
                0,
                200,
                60,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap()
        };
        test(Editor { focus, pid: std::process::id(), kind });
        // SAFETY: Destroy the test-owned control on its creating thread.
        unsafe { DestroyWindow(focus).unwrap() };
    }

    #[test]
    fn native_editors_guard_access_preserve_unicode_and_undo() {
        // Keep the system control classes on one UI thread. In particular,
        // don't initialize Edit on another thread while msftedit is loading.
        for (style, reason) in [(ES_READONLY, "只读"), (ES_PASSWORD, "密码")] {
            hidden_editor(w!("EDIT"), Kind::Plain, style, |editor| {
                assert!(editor.check_access().unwrap_err().to_string().contains(reason));
            });
        }
        // SAFETY: Load only the system RichEdit implementation. Unload it
        // once the last control has been destroyed.
        let rich = unsafe { LoadLibraryExW(w!("msftedit.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.unwrap();
        for (class, kind) in [(w!("EDIT"), Kind::Plain), (w!("RICHEDIT50W"), Kind::Rich)] {
            hidden_editor(class, kind, ES_MULTILINE, |editor| {
                assert!(editor.native());
                editor.check_access().unwrap();
                let original = editor.read().unwrap();
                assert_eq!(original, "周五\r\n确认预算🙂");
                let reply: Vec<_> = "收到\r\n稍后发给你\0".encode_utf16().collect();
                editor.replace(&reply, true).unwrap();
                assert_eq!(editor.read().unwrap(), "收到\r\n稍后发给你");
                editor.message(EM_UNDO, 0, 0).unwrap();
                assert_eq!(editor.read().unwrap(), original);
            });
        }
        // SAFETY: The matching LoadLibraryExW succeeded above.
        unsafe { FreeLibrary(rich).unwrap() };
    }
}
