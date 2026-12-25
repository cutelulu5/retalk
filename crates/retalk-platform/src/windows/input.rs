use super::{
    Editor,
    clipboard::{sequence, Clipboard, Snapshot},
    events::down,
    WindowsBackend,
};
use crate::{
    input::{self, copied_stamp, Chord, Edit, Keyboard, CLIPBOARD_DELAY},
    ActiveWindowInfo, PlatformResult,
};
use ::windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    KEYBD_EVENT_FLAGS, VIRTUAL_KEY, VK_HOME, VK_END, VK_LEFT, VK_C, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RIGHT, VK_RWIN, VK_SHIFT, VK_V,
};
use std::{mem::size_of, thread, time::{Duration, Instant}};

fn key(vk: VIRTUAL_KEY, release: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if release {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(vk, VK_RIGHT | VK_LEFT | VK_HOME | VK_END) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() },
        },
    }
}

fn wait_for_release() -> PlatformResult<()> {
    let deadline = Instant::now() + Duration::from_millis(700);
    while [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN].into_iter().any(down) {
        if Instant::now() >= deadline {
            return Err("请先松开快捷键，再重新触发".into());
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

/// Keep the modifiers and navigation keystrokes together in one batch.
fn send(win: &ActiveWindowInfo, editor: Editor, chords: &[Chord]) -> PlatformResult<()> {
    let mut batch = Vec::with_capacity(4 * chords.len());
    let mut keys = Vec::with_capacity(4 * chords.len());
    for chord in chords {
        let (ctrl, shift, vk) = match chord {
            Chord::Start => (true, false, VK_HOME),
            Chord::SelectToStart => (true, true, VK_HOME),
            Chord::SelectToEnd => (true, true, VK_END),
            Chord::Left => (false, false, VK_LEFT),
            Chord::Right => (false, false, VK_RIGHT),
            Chord::Copy => (true, false, VK_C),
            Chord::Paste => (true, false, VK_V),
        };
        if ctrl { keys.push((VK_CONTROL, false)); }
        if shift { keys.push((VK_SHIFT, false)); }
        keys.extend([(vk, false), (vk, true)]);
        if shift { keys.push((VK_SHIFT, true)); }
        if ctrl { keys.push((VK_CONTROL, true)); }
    }
    for &(vk, up) in &keys {
        batch.push(key(vk, up));
    }
    editor.check(win)?;
    // SAFETY: All INPUT union tags identify initialized KEYBDINPUT values.
    // SendInput borrows the contiguous slice only for this call.
    let count = unsafe { SendInput(&batch, size_of::<INPUT>() as i32) } as usize;
    if count != batch.len() {
        // Release any key whose key-up was rejected as part of a partial send.
        let mut held = Vec::new();
        for &(vk, up) in keys.iter().take(count) {
            if up { held.pop(); } else { held.push(vk); }
        }
        for vk in held.into_iter().rev() {
            // SAFETY: This one-entry slice is initialized exactly like batch.
            unsafe { SendInput(&[key(vk, true)], size_of::<INPUT>() as i32) };
        }
        return Err("输入框拒绝按键，请确认应用权限一致".into());
    }
    Ok(())
}

impl WindowsBackend {
    fn suspend_trigger(&self, suspend: bool) -> PlatformResult<()> {
        if let Some(listener) = self.events.lock().map_err(|_| "Win32 listener poisoned")?.as_mut() {
            listener.suspend_conflicting_trigger(suspend)?;
        }
        Ok(())
    }

    pub(super) fn edit(&self, win: &ActiveWindowInfo, editor: Editor, edit: Edit<'_>) -> PlatformResult<Option<String>> {
        let _guard = self.editing.lock().map_err(|_| "Win32 input lock poisoned")?;
        editor.check(win)?;
        wait_for_release()?;
        let clipboard = Clipboard::new()?;
        self.suspend_trigger(true)?;
        let result = transaction(win, editor, edit, &clipboard);
        let resumed = self.suspend_trigger(false);
        let draft = result?;
        resumed?;
        Ok(draft)
    }
}

fn transaction(
    win: &ActiveWindowInfo, editor: Editor, edit: Edit<'_>, clipboard: &Clipboard,
) -> PlatformResult<Option<String>> {
    let open = clipboard.open()?;
    let backup = open.snapshot()?;
    let mut keys = WinKeys { win, editor, clipboard, backup, expected: sequence(), changed: false, pasted: false };
    drop(open);
    let result = input::run(edit, &mut keys);
    if keys.changed {
        clipboard.restore(keys.backup, keys.expected, keys.pasted)?;
    }
    result
}

struct WinKeys<'a> {
    win: &'a ActiveWindowInfo,
    editor: Editor,
    clipboard: &'a Clipboard,
    backup: Snapshot,
    expected: u32,
    changed: bool,
    pasted: bool,
}

impl Keyboard for WinKeys<'_> {
    fn send(&self, keys: &[Chord]) -> PlatformResult<()> {
        wait_for_release()?;
        send(self.win, self.editor, keys)
    }

    fn copy(&mut self, keys: &[Chord]) -> PlatformResult<Option<String>> {
        if sequence() != self.expected {
            return Err("剪贴板已变化，请重新触发".into());
        }
        self.send(keys)?;
        let Some(copied) = copied_stamp(self.expected, || Ok(sequence()))? else {
            return Ok(None);
        };
        let open = self.clipboard.open()?;
        if sequence() != copied {
            return Err("剪贴板已变化，请重新触发".into());
        }
        self.changed = true;
        let text = open.text();
        self.expected = sequence();
        self.editor.check(self.win)?;
        text
    }

    fn paste(&mut self, text: &str) -> PlatformResult<()> {
        let mut open = self.clipboard.open()?;
        self.editor.check(self.win)?;
        if sequence() != self.expected {
            return Err("剪贴板已变化，请重新触发".into());
        }
        open.put_text(text, &mut self.backup)?;
        drop(open);
        self.changed = true;
        self.pasted = true;
        self.expected = sequence();
        if !self.clipboard.is_owner() || sequence() != self.expected {
            return Err("剪贴板已变化，请重新触发".into());
        }
        self.send(&[Chord::Paste])?;
        self.clipboard.wait_for_read()?;
        // A clipboard monitor might be the first reader. Give the target a
        // dispatch interval on both sides of the synchronous message.
        thread::sleep(CLIPBOARD_DELAY);
        self.editor.wait_for_paste()?;
        thread::sleep(CLIPBOARD_DELAY);
        Ok(())
    }
}
