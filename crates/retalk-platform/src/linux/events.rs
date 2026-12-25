use super::keymap::{Binding, Keymap, CONTROL, LOCK, LOCK_STATES, MOD2};
use crate::{HotkeySpec, PlatformEvent, PlatformResult};
use rustix::event::{poll, PollFd, PollFlags};
use std::{
    io::{Read, Write},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{ConnectionExt as _, GrabMode, ModMask, Window},
        Event,
    },
    rust_connection::RustConnection,
};

impl Keymap {
    pub fn read(conn: &RustConnection) -> PlatformResult<Self> {
        let setup = conn.setup();
        let first = setup.min_keycode;
        let count = setup.max_keycode - first + 1;
        let mapping = conn.get_keyboard_mapping(first, count)?.reply()?;
        Self::new(first, mapping.keysyms_per_keycode, mapping.keysyms)
    }
}

struct Grabs {
    conn: RustConnection,
    root: Window,
    trigger: Binding,
    preview: [(Binding, PlatformEvent); 3],
    enabled: bool,
}

impl Grabs {
    fn new(spec: HotkeySpec) -> PlatformResult<Self> {
        let (conn, screen) = RustConnection::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let map = Keymap::read(&conn)?;
        let trigger = Binding::trigger(&map, spec)?;
        let preview = [
            (Binding { code: map.code(0xff09)?, modifiers: 0 }, PlatformEvent::PreviewAccept),
            (Binding { code: map.code(0xff1b)?, modifiers: 0 }, PlatformEvent::PreviewCancel),
            (Binding { code: map.code(b'r'.into())?, modifiers: CONTROL }, PlatformEvent::PreviewRegenerate),
        ];
        let grabs = Self { conn, root, trigger, preview, enabled: false };
        grabs.change(&[trigger], true).map_err(|_| "无法注册快捷键，可能已被其他应用占用")?;
        Ok(grabs)
    }

    fn change(&self, keys: &[Binding], grab: bool) -> PlatformResult<()> {
        let mut installed = Vec::new();
        for key in keys {
            for lock in LOCK_STATES {
                let mask = ModMask::from(key.modifiers | lock);
                if grab {
                    let cookie = self.conn.grab_key(
                        false, self.root, mask, key.code, GrabMode::ASYNC, GrabMode::ASYNC,
                    )?;
                    if let Err(error) = cookie.check() {
                        // A shortcut owned by another client must not leave a partial preview.
                        for (code, mask) in installed {
                            self.conn.ungrab_key(code, self.root, mask)?.check()?;
                        }
                        return Err(error.into());
                    }
                    installed.push((key.code, mask));
                } else {
                    self.conn.ungrab_key(key.code, self.root, mask)?.check()?;
                }
            }
        }
        self.conn.flush()?;
        Ok(())
    }

    fn set_preview(&mut self, enabled: bool) -> PlatformResult<()> {
        if self.enabled != enabled {
            // A configured Ctrl+R remains registered, but changes meaning in preview.
            let keys: Vec<_> = self.preview.iter().map(|p| p.0).filter(|k| *k != self.trigger).collect();
            self.change(&keys, enabled)?;
            self.enabled = enabled;
        }
        Ok(())
    }

    fn dispatch(&self, key: Binding) -> Option<PlatformEvent> {
        if self.enabled {
            if let Some((_, event)) = self.preview.iter().find(|(binding, _)| *binding == key) {
                return Some(*event);
            }
        }
        (key == self.trigger).then_some(PlatformEvent::TriggerHotkey)
    }

    fn run(
        mut self,
        mut control: UnixStream,
        ack: Sender<PlatformResult<()>>,
        tx: Sender<PlatformEvent>,
    ) -> PlatformResult<()> {
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                if let Event::KeyPress(e) = event {
                    let key = Binding {
                        code: e.detail,
                        modifiers: u16::from(e.state) & 0xff & !(LOCK | MOD2),
                    };
                    if let Some(action) = self.dispatch(key) {
                        tx.send(action)?;
                    }
                }
            }
            // Block without idle polling. A control byte wakes the thread even
            // if no key is pressed, and callers wait for checked X11 replies.
            let mut fds = [
                PollFd::new(self.conn.stream(), PollFlags::IN),
                PollFd::new(&control, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                result => { result?; }
            }
            if !fds[1].revents().is_empty() {
                let mut byte = [0];
                if control.read(&mut byte)? == 0 {
                    return Ok(());
                }
                let result = match byte[0] {
                    0 => self.set_preview(false),
                    1 => self.set_preview(true),
                    2 => self.change(&[self.trigger], false),
                    3 => self.change(&[self.trigger], true),
                    _ => return Err("bad listener command".into()),
                };
                if ack.send(result).is_err() {
                    return Ok(());
                }
            }
        }
    }
}

pub(super) struct Listener {
    control: UnixStream,
    ack: Receiver<PlatformResult<()>>,
    worker: Option<JoinHandle<()>>,
    conflicts: bool,
}

impl Listener {
    pub fn start(trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<Self> {
        let (control, read) = UnixStream::pair()?;
        let (reply, ack) = mpsc::channel();
        let worker = thread::Builder::new().name("retalk-x11-keys".into()).spawn(move || {
            match Grabs::new(trigger) {
                Ok(grabs) => {
                    if reply.send(Ok(())).is_ok() {
                        // Dropping this connection releases every passive grab on any exit.
                        let _ = grabs.run(read, reply, tx);
                    }
                }
                Err(e) => { let _ = reply.send(Err(e)); }
            }
        })?;
        let listener = Self {
            control, ack, worker: Some(worker), conflicts: trigger.conflicts_with_input(),
        };
        listener.ack.recv()??;
        Ok(listener)
    }

    fn command(&mut self, byte: u8) -> PlatformResult<()> {
        self.control.write_all(&[byte])?;
        self.ack.recv()?
    }

    pub fn preview(&mut self, enabled: bool) -> PlatformResult<()> {
        self.command(u8::from(enabled))
    }

    pub fn suspend_conflicting_trigger(&mut self, suspend: bool) -> PlatformResult<()> {
        if self.conflicts {
            self.command(if suspend { 2 } else { 3 })?;
        }
        Ok(())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.control.shutdown(Shutdown::Write);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
