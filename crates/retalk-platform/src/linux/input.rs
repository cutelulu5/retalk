use super::{clipboard::{Clipboard, Snapshot}, keymap::Keymap, LinuxBackend};
use crate::{
    input::{self, copied_stamp, Chord, Edit, Keyboard, CLIPBOARD_DELAY},
    ActiveWindowInfo, PlatformResult,
};
use std::{thread, time::{Duration, Instant}};
use x11rb::{
    protocol::{
        xproto::{ConnectionExt as _, KEY_PRESS_EVENT, KEY_RELEASE_EVENT},
        xtest::ConnectionExt as _,
    },
    CURRENT_TIME, NONE,
};

impl LinuxBackend {
    /// Wait for the passive grab and any physical trigger modifiers to end.
    /// Injecting while Alt+R is still held could redirect the editor shortcuts to our grab.
    fn wait_for_release(&self) -> PlatformResult<()> {
        let deadline = Instant::now() + Duration::from_millis(700);
        while self.conn.query_keymap()?.reply()?.keys.iter().any(|&b| b != 0) {
            if Instant::now() >= deadline {
                return Err("keyboard still in use".into());
            }
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn chord(&self, win: &ActiveWindowInfo, modifiers: &[u8], key: u8) -> PlatformResult<()> {
        self.check_window(win)?;
        let fake = |kind, code| {
            self.conn.xtest_fake_input(kind, code, CURRENT_TIME, self.root, 0, 0, 0)
        };
        // Queue both releases before awaiting any server-side error.
        let down = modifiers.iter().map(|&code| fake(KEY_PRESS_EVENT, code)).collect::<Result<Vec<_>, _>>()?;
        let press = fake(KEY_PRESS_EVENT, key)?;
        let release = fake(KEY_RELEASE_EVENT, key)?;
        let up = modifiers.iter().rev().map(|&code| fake(KEY_RELEASE_EVENT, code)).collect::<Result<Vec<_>, _>>()?;
        for cookie in down { cookie.check()?; }
        press.check()?;
        release.check()?;
        for cookie in up { cookie.check()?; }
        Ok(())
    }

    fn suspend_trigger(&self, suspend: bool) -> PlatformResult<()> {
        if let Some(listener) = self.events.lock().map_err(|_| "X11 listener poisoned")?.as_mut() {
            listener.suspend_conflicting_trigger(suspend)?;
        }
        Ok(())
    }

    pub(super) fn edit(&self, win: &ActiveWindowInfo, edit: Edit<'_>) -> PlatformResult<Option<String>> {
        let mut guard = self.clipboard.lock().map_err(|_| "X11 clipboard poisoned")?;
        self.check_window(win)?;
        self.conn.xtest_get_version(2, 2)?.reply()?;
        let map = Keymap::read(&self.conn)?;
        if guard.is_none() {
            *guard = Some(Clipboard::new()?);
        }
        let clipboard = guard.as_mut().ok_or("clipboard unavailable")?;
        self.wait_for_release()?;
        self.check_window(win)?;
        let owner = clipboard.owner()?;
        let backup = clipboard.snapshot()?;
        self.check_window(win)?;
        let mut keys = XKeys {
            backend: self,
            win,
            ctrl: map.code(0xffe3)?,
            shift: map.code(0xffe1)?,
            map,
            clipboard,
            backup: &backup,
            expected: owner,
        };
        self.suspend_trigger(true)?;
        let result = input::run(edit, &mut keys);
        let expected = keys.expected;
        let restored = clipboard.restore(backup, expected);
        let resumed = self.suspend_trigger(false);
        let draft = result?;
        restored?;
        resumed?;
        Ok(draft)
    }
}

struct XKeys<'a> {
    backend: &'a LinuxBackend,
    win: &'a ActiveWindowInfo,
    map: Keymap,
    ctrl: u8,
    shift: u8,
    clipboard: &'a mut Clipboard,
    backup: &'a Snapshot,
    expected: u32,
}

impl XKeys<'_> {
    fn check(&self) -> PlatformResult<()> {
        self.backend.wait_for_release()?;
        self.backend.check_window(self.win)?;
        if self.clipboard.owner()? != self.expected {
            return Err("剪贴板已变化，请重新触发".into());
        }
        Ok(())
    }
}

impl Keyboard for XKeys<'_> {
    fn send(&self, keys: &[Chord]) -> PlatformResult<()> {
        let modifiers = [self.ctrl, self.shift];
        for key in keys {
            let (count, symbol) = match key {
                Chord::Start => (1, 0xff50),
                Chord::SelectToStart => (2, 0xff50),
                Chord::SelectToEnd => (2, 0xff57),
                Chord::Left => (0, 0xff51),
                Chord::Right => (0, 0xff53),
                Chord::Copy => (1, u32::from(b'c')),
                Chord::Paste => (1, u32::from(b'v')),
            };
            self.backend.chord(self.win, &modifiers[..count], self.map.code(symbol)?)?;
        }
        Ok(())
    }

    fn copy(&mut self, keys: &[Chord]) -> PlatformResult<Option<String>> {
        self.check()?;
        self.expected = self.clipboard.mark(self.backup)?;
        self.send(keys)?;
        let Some(owner) = copied_stamp(self.expected, || self.clipboard.owner())? else {
            return Ok(None);
        };
        let window = self.backend.check_window(self.win)?;
        if owner == NONE {
            self.expected = owner;
            return Ok(None);
        }
        // A change of owner alone does not identify a copy. For example, a
        // manager may claim CLIPBOARD with an unrelated previous selection.
        if let (Some(active), Some(source)) =
            (self.backend.process_id(window), self.backend.process_id(owner))
        {
            if source != active {
                return Err("复制来源不是当前应用，请重试".into());
            }
        }
        self.expected = owner;
        let text = self.clipboard.text()?;
        self.check()?;
        Ok(text)
    }

    fn paste(&mut self, text: &str) -> PlatformResult<()> {
        self.check()?;
        self.expected = self.clipboard.put_text(text)?;
        self.check()?;
        self.send(&[Chord::Paste])?;
        thread::sleep(CLIPBOARD_DELAY);
        Ok(())
    }
}
