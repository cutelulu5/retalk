//! One instance per interactive Windows session. The hidden window owns the
//! notification icon and receives a fixed, payload-free settings message.
use crate::DesktopRequest;
use retalk_platform::PlatformResult;
use std::{
    cell::OnceCell,
    mem::size_of,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::watch;
use windows::{
    core::{w, Error, HSTRING, PCWSTR},
    Win32::{
        Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT,
            POINT, WPARAM,
        },
        System::{
            Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE},
            LibraryLoader::GetModuleHandleW,
            Threading::CreateMutexW,
        },
        UI::{
            Shell::{
                Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                NOTIFY_ICON_MESSAGE,
            },
            WindowsAndMessaging::*,
        },
    },
};

const CLASS: PCWSTR = w!("ReTalk.Desktop.Notify");
const SINGLETON: PCWSTR = w!("Local\\ReTalk.Desktop.v1");
const OPEN_SETTINGS: u32 = WM_APP + 20;
const ICON_EVENT: u32 = WM_APP + 21;
const SETTINGS: usize = 1;
const QUIT: usize = 2;

pub(super) fn console() {
    // SAFETY: Preserve redirected stdout (including the self-check tests).
    // A GUI executable launched interactively has no existing console.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_err() {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

pub(super) fn report_error(error: &str) {
    let message = HSTRING::from(error);
    // SAFETY: Both strings are live until the synchronous dialog returns.
    unsafe { MessageBoxW(None, &message, w!("ReTalk"), MB_ICONERROR | MB_OK) };
}

struct Singleton(HANDLE);

impl Drop for Singleton {
    fn drop(&mut self) {
        // SAFETY: Owned handle from CreateMutexW. This mutex is a name
        // reservation only; no thread ever acquires or releases ownership.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub(super) struct Instance {
    _singleton: Singleton,
    hwnd: HWND,
    worker: Option<JoinHandle<()>>,
}

impl Instance {
    pub(super) fn start(requests: watch::Sender<DesktopRequest>) -> PlatformResult<Option<Self>> {
        // SAFETY: A process-local handle to a named, non-inheritable mutex.
        // GetLastError must immediately follow the creation call.
        let (singleton, exists) = unsafe {
            let guard = Singleton(CreateMutexW(None, false, SINGLETON)?);
            (guard, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if exists {
            // Two shortcuts can be launched before the first window exists.
            for _ in 0..50 {
                // SAFETY: No pointers or application data cross this boundary.
                if let Ok(hwnd) = unsafe { FindWindowW(CLASS, None) } {
                    let mut pid = 0;
                    unsafe {
                        GetWindowThreadProcessId(hwnd, Some(&mut pid));
                        if pid != 0 {
                            let _ = AllowSetForegroundWindow(pid);
                        }
                        PostMessageW(Some(hwnd), OPEN_SETTINGS, WPARAM(0), LPARAM(0))?;
                    }
                    return Ok(None);
                }
                thread::sleep(Duration::from_millis(20));
            }
            return Err("ReTalk 正在启动或退出，请稍后重试。".into());
        }
        let (ready, startup) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name("retalk-tray".into()).spawn(move || {
            let hwnd = match create_window(requests) {
                Ok(hwnd) => hwnd,
                Err(err) => {
                    let _ = ready.send(Err(err));
                    return;
                }
            };
            // Send only the opaque window value. All window and tray state
            // stays on this thread, and the caller can only post WM_CLOSE.
            let _ = ready.send(Ok(hwnd.0 as usize));
            notify_icon(hwnd, NIM_ADD);
            let mut message = MSG::default();
            // SAFETY: All messages are retrieved and dispatched on the thread
            // that created the window. WM_DESTROY terminates the loop.
            unsafe {
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                    DispatchMessageW(&message);
                }
            }
        })?;
        let hwnd = HWND(startup.recv()?? as *mut _);
        Ok(Some(Self { _singleton: singleton, hwnd, worker: Some(worker) }))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            // SAFETY: No external pointers. Close the icon on its own thread.
            if !worker.is_finished() {
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            let _ = worker.join();
        }
    }
}

struct Tray {
    requests: watch::Sender<DesktopRequest>,
    taskbar_created: u32,
    icon: HICON,
}

thread_local! {
    static TRAY: OnceCell<Tray> = const { OnceCell::new() };
}

fn create_window(requests: watch::Sender<DesktopRequest>) -> windows::core::Result<HWND> {
    // SAFETY: The class uses this module's static callback and a constant name.
    // LoadIcon returns a shared resource owned by the module, not by this thread.
    unsafe {
        let module = HINSTANCE(GetModuleHandleW(None)?.0);
        let icon = LoadIconW(Some(module), PCWSTR(std::ptr::without_provenance(101)))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        TRAY.with(|cell| { let _ = cell.set(Tray { requests, taskbar_created, icon }); });
        let class = WNDCLASSW {
            hInstance: module,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        // An invisible top-level window receives Explorer restart broadcasts.
        CreateWindowExW(
            WS_EX_TOOLWINDOW, CLASS, w!("ReTalk"), WS_POPUP, 0, 0, 0, 0,
            None, None, Some(module), None,
        )
    }
}

fn notify_icon(hwnd: HWND, action: NOTIFY_ICON_MESSAGE) {
    TRAY.with(|cell| {
        let Some(tray) = cell.get() else { return };
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON_EVENT,
            hIcon: tray.icon,
            ..Default::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip("ReTalk · 打开设置".encode_utf16()) {
            *slot = unit;
        }
        // SAFETY: Shell copies this structure during the call. A desktop
        // without Explorer still supports the shortcut and repeated launches.
        let _ = unsafe { Shell_NotifyIconW(action, &data) };
    });
}

fn request(value: DesktopRequest) {
    TRAY.with(|cell| {
        if let Some(tray) = cell.get() {
            tray.requests.send_replace(value);
        }
    });
}

fn menu(hwnd: HWND) {
    // SAFETY: The menu and cursor position live for this synchronous call;
    // the tray thread exclusively owns this menu and destroys it afterwards.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let mut pos = POINT::default();
        let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("打开设置"));
        let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("退出 ReTalk"));
        if GetCursorPos(&mut pos).is_ok() {
            let _ = SetForegroundWindow(hwnd);
            let command = TrackPopupMenu(
                menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pos.x, pos.y, None, hwnd, None,
            );
            let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            match command.0 as usize {
                SETTINGS => request(DesktopRequest::Settings),
                QUIT => request(DesktopRequest::Quit),
                _ => {}
            }
        }
        let _ = DestroyMenu(menu);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        OPEN_SETTINGS => request(DesktopRequest::Settings),
        ICON_EVENT => match l.0 as u32 {
            WM_LBUTTONUP => request(DesktopRequest::Settings),
            WM_RBUTTONUP => menu(hwnd),
            _ => {}
        },
        WM_DESTROY => {
            notify_icon(hwnd, NIM_DELETE);
            // SAFETY: This thread only hosts the tray window.
            unsafe { PostQuitMessage(0) };
        }
        id if id != 0 && TRAY.with(|cell| cell.get().is_some_and(|t| t.taskbar_created == id)) => {
            notify_icon(hwnd, NIM_ADD);
        }
        // SAFETY: Other messages and their original arguments go to Windows.
        _ => return unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
    LRESULT(0)
}
