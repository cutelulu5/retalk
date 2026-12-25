//! Optional, read-only access to the focused Windows UI Automation editor.
//! Never enumerate the desktop or read sibling controls or a document's text.
use super::screen_rect;
use crate::{PlatformResult, ScreenRect};
use ::windows::Win32::{
    System::{
        Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        Ole::{
            SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound,
            SafeArrayGetUBound,
        },
    },
    UI::Accessibility::{
        CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationValuePattern,
        UIA_EditControlTypeId, UIA_ValuePatternId,
    },
};

#[derive(Default)]
pub(super) struct Details {
    pub id: Option<Vec<i32>>,
    pub bounds: Option<ScreenRect>,
    pub text: Option<String>,
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created only after successful initialization on this thread.
        // All interfaces in focused() have been dropped before this point.
        unsafe { CoUninitialize() };
    }
}

// The runtime ID distinguishes two accessible editors sharing one HWND.
// It is used only during this preview, never persisted in the contact book.
fn runtime_id(element: &IUIAutomationElement) -> Option<Vec<i32>> {
    // SAFETY: GetRuntimeId transfers a one-dimensional integer SAFEARRAY.
    // Check element size and dimensions before copying any data, then free
    // the array exactly once on both success and failure.
    unsafe {
        let array = element.GetRuntimeId().ok()?;
        if array.is_null() {
            return None;
        }
        let read = || {
            if SafeArrayGetDim(array) != 1 || SafeArrayGetElemsize(array) != 4 {
                return None;
            }
            let start = SafeArrayGetLBound(array, 1).ok()?;
            let end = SafeArrayGetUBound(array, 1).ok()?;
            if !(0..64).contains(&end.checked_sub(start)?) {
                return None;
            }
            (start..=end)
                .map(|index| {
                    let mut word = 0i32;
                    SafeArrayGetElement(array, &index, (&mut word as *mut i32).cast()).ok()?;
                    Some(word)
                })
                .collect()
        };
        let id = read();
        let _ = SafeArrayDestroy(array);
        id
    }
}

pub(super) fn focused(pid: u32, scale: f64, read_text: bool) -> PlatformResult<Details> {
    let mut details = Details::default();
    // SAFETY: Runs synchronously on a worker thread with no await points.
    // Only call COM methods on interfaces returned by the system. Do not
    // change focus. Providers can be unavailable for custom-rendered apps.
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return Ok(details);
        }
        let _apartment = Apartment;
        let Ok(client): Result<IUIAutomation2, _> =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
        else {
            return Ok(details);
        };
        let _ = client.SetConnectionTimeout(350);
        let _ = client.SetTransactionTimeout(350);
        let Ok(element) = client.GetFocusedElement() else {
            return Ok(details);
        };
        let password = element.CurrentIsPassword();
        if password.as_ref().is_ok_and(|v| v.as_bool()) {
            return Err("密码输入框已跳过".into());
        }
        if element.CurrentProcessId().ok() != Some(pid as i32)
            || element.CurrentControlType().ok() != Some(UIA_EditControlTypeId)
            || !element.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool())
        {
            return Ok(details);
        }
        if password.is_err() {
            return Err("无法确认当前输入框是否为密码框，已跳过".into());
        }
        details.id = runtime_id(&element);
        details.bounds = element
            .CurrentBoundingRectangle()
            .ok()
            .filter(|r| r.right > r.left && r.bottom > r.top)
            .map(|rect| screen_rect(rect).logical(scale));
        if let Ok(value) = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            if value.CurrentIsReadOnly().is_ok_and(|v| v.as_bool()) {
                return Err("当前输入框只读".into());
            }
            if read_text {
                details.text = value.CurrentValue().ok().map(|s| s.to_string());
            }
        }
    }
    Ok(details)
}
