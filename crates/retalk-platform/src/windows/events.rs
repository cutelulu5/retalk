use crate::{HotkeyKey, HotkeySpec, PlatformEvent, PlatformResult};
use ::windows::Win32::{
    Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT,
            MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE,
            VK_F1, VK_LWIN, VK_MENU, VK_R, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB,
        },
        WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, PeekMessageW, PostQuitMessage, PostThreadMessageW,
            SetWindowsHookExW, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE,
            WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
            WM_SYSKEYUP,
        },
    },
};
use std::{
    cell::RefCell,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

const HOTKEY_ID: i32 = 1;
const CONTROL_MESSAGE: u32 = WM_APP + 1;

pub(super) fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: A virtual key value is passed by value. Only the current high bit matters.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

struct HookState {
    tx: Sender<PlatformEvent>,
    consumed: [bool; 3],
}

// WH_KEYBOARD_LL callbacks run on the installing thread. No global raw pointer
// or cross-thread hook state is needed.
thread_local! {
    static PREVIEW: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

fn consume(vk: u32, pressed: bool) -> bool {
    let (slot, event) = match VIRTUAL_KEY(vk as u16) {
        VK_TAB => (0, PlatformEvent::PreviewAccept),
        VK_ESCAPE => (1, PlatformEvent::PreviewCancel),
        VK_R => (2, PlatformEvent::PreviewRegenerate),
        _ => return false,
    };
    PREVIEW.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else { return false };
        let Some(state) = guard.as_mut() else { return false };
        if !pressed {
            return std::mem::take(&mut state.consumed[slot]);
        }
        if state.consumed[slot] {
            return true; // auto-repeat
        }
        if down(VK_CONTROL) != (slot == 2) || down(VK_MENU) || down(VK_SHIFT)
            || down(VK_LWIN) || down(VK_RWIN)
        {
            return false;
        }
        if state.tx.send(event).is_err() {
            // SAFETY: Request termination only for the current listener thread.
            unsafe { PostQuitMessage(0) };
            return false;
        }
        state.consumed[slot] = true;
        true
    })
}

unsafe extern "system" fn keyboard_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let message = w.0 as u32;
    if code == 0 && l.0 != 0 && matches!(message, WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP) {
        // SAFETY: For HC_ACTION Windows supplies a KBDLLHOOKSTRUCT valid only
        // for the callback. Copy just its virtual key before returning.
        let key = unsafe { (*(l.0 as *const KBDLLHOOKSTRUCT)).vkCode };
        if consume(key, matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)) {
            return LRESULT(1);
        }
    }
    // SAFETY: Pass the original, untouched callback arguments to the next hook.
    unsafe { CallNextHookEx(None, code, w, l) }
}

struct Registration {
    modifiers: HOT_KEY_MODIFIERS,
    vk: u32,
    registered: bool,
    hook: Option<HHOOK>,
}

impl Registration {
    fn new(spec: HotkeySpec) -> PlatformResult<Self> {
        let vk = match spec.key {
            HotkeyKey::Letter(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase() as u32,
            HotkeyKey::Digit(n @ 0..=9) => u32::from(b'0' + n),
            HotkeyKey::Space => u32::from(VK_SPACE.0),
            HotkeyKey::Function(n @ 1..=12) => u32::from(VK_F1.0) + u32::from(n - 1),
            _ => return Err("触发快捷键无效".into()),
        };
        let mut modifiers = MOD_NOREPEAT;
        for (enabled, mask) in [
            (spec.ctrl, MOD_CONTROL), (spec.alt, MOD_ALT),
            (spec.shift, MOD_SHIFT), (spec.super_key, MOD_WIN),
        ] {
            if enabled {
                modifiers |= mask;
            }
        }
        let mut state = Self { modifiers, vk, registered: false, hook: None };
        state.register(true)?;
        Ok(state)
    }

    fn register(&mut self, enabled: bool) -> PlatformResult<()> {
        if enabled == self.registered {
            return Ok(());
        }
        // SAFETY: A null HWND binds this ID to the owning message-loop thread.
        unsafe {
            if enabled {
                RegisterHotKey(None, HOTKEY_ID, self.modifiers, self.vk)
                    .map_err(|e| format!("无法注册快捷键，可能已被系统或其他应用占用（{e}）"))?;
            } else {
                UnregisterHotKey(None, HOTKEY_ID)?;
            }
        }
        self.registered = enabled;
        Ok(())
    }

    fn preview(&mut self, enabled: bool, tx: &Sender<PlatformEvent>) -> PlatformResult<()> {
        if enabled && self.hook.is_none() {
            // SAFETY: The process module contains the static callback and stays
            // loaded while the installing thread pumps messages.
            let module = unsafe { GetModuleHandleW(None)? };
            // SAFETY: The callback uses the required system ABI, and the hook
            // is removed on this same thread before its state is destroyed.
            self.hook = Some(unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(HINSTANCE(module.0)), 0)?
            });
            PREVIEW.with(|slot| slot.replace(Some(HookState { tx: tx.clone(), consumed: [false; 3] })));
        } else if !enabled {
            self.unhook()?;
        }
        Ok(())
    }

    fn unhook(&mut self) -> PlatformResult<()> {
        if let Some(hook) = self.hook {
            // SAFETY: This is the live hook owned by this registration.
            unsafe { UnhookWindowsHookEx(hook)? };
            self.hook = None;
            PREVIEW.with(|slot| slot.replace(None));
        }
        Ok(())
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = self.unhook();
        let _ = self.register(false);
    }
}

#[derive(Clone, Copy)]
enum Command {
    Preview(bool),
    Suspend(bool),
}

pub(super) struct Listener {
    id: u32,
    worker: Option<JoinHandle<()>>,
    commands: Sender<Command>,
    ack: Receiver<PlatformResult<()>>,
    conflicts: bool,
}

impl Listener {
    pub fn start(trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<Self> {
        let (ready, startup) = mpsc::channel::<PlatformResult<u32>>();
        let (commands, rx) = mpsc::channel();
        let (reply, ack) = mpsc::channel();
        let worker = thread::Builder::new().name("retalk-win32-keys".into()).spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: PeekMessageW ensures the current thread owns a message queue
            // before the thread ID is published. msg is a writable stack value.
            let id = unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                GetCurrentThreadId()
            };
            let mut state = match Registration::new(trigger) {
                Ok(state) => state,
                Err(e) => {
                    let _ = ready.send(Err(e));
                    return;
                }
            };
            if ready.send(Ok(id)).is_err() {
                return;
            }
            // SAFETY: msg remains valid on this thread. Zero (quit) and -1
            // (failure) both leave the loop and release the hook and hotkey.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                match msg.message {
                    WM_HOTKEY if msg.wParam.0 == HOTKEY_ID as usize => {
                        if tx.send(PlatformEvent::TriggerHotkey).is_err() {
                            break;
                        }
                    }
                    CONTROL_MESSAGE => {
                        let Ok(command) = rx.try_recv() else { continue };
                        let result = match command {
                            Command::Preview(enabled) => state.preview(enabled, &tx),
                            Command::Suspend(suspend) => state.register(!suspend),
                        };
                        if reply.send(result).is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        })?;
        let id = startup.recv()??;
        Ok(Self {
            id, worker: Some(worker), commands, ack, conflicts: trigger.conflicts_with_input(),
        })
    }

    fn command(&mut self, command: Command) -> PlatformResult<()> {
        self.commands.send(command)?;
        // SAFETY: Only a wake-up is posted. The payload stays in a Rust channel.
        unsafe { PostThreadMessageW(self.id, CONTROL_MESSAGE, WPARAM(0), LPARAM(0))? };
        self.ack.recv()?
    }

    pub fn preview(&mut self, enabled: bool) -> PlatformResult<()> {
        self.command(Command::Preview(enabled))
    }

    pub fn suspend_conflicting_trigger(&mut self, suspend: bool) -> PlatformResult<()> {
        if self.conflicts {
            self.command(Command::Suspend(suspend))?;
        }
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            if !worker.is_finished() {
                // SAFETY: This queue belongs to the listener and receives no pointers.
                let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
            let _ = worker.join();
        }
    }
}
