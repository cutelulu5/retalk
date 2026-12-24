//! ICCCM CLIPBOARD only. A restored X11 selection needs a live owner, even
//! after apply_reply_text returns. Both incoming and outgoing INCR transfers
//! are handled without a GUI event loop.
use crate::PlatformResult;
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use std::{
    collections::HashMap,
    ops::Range,
    sync::Arc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux,
            EventMask, PropMode, Property, SelectionNotifyEvent, SelectionRequestEvent, Window,
            WindowClass, SELECTION_NOTIFY_EVENT,
        },
        Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD, TARGETS, INCR, MULTIPLE, TIMESTAMP, SAVE_TARGETS, DELETE,
        INSERT_SELECTION, INSERT_PROPERTY,
        UTF8_STRING, TEXT, _RETALK_SELECTION,
        PLAIN: b"text/plain",
        UTF8: b"text/plain;charset=utf-8",
    }
}

const CHUNK: usize = 64 * 1024;
const MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone)]
struct Content {
    target: Atom,
    kind: Atom,
    format: u8,
    bytes: Arc<[u8]>,
}

impl Content {
    fn put(
        &self, conn: &RustConnection, window: Window, property: Atom, range: Range<usize>,
    ) -> PlatformResult<()> {
        let bytes = &self.bytes[range];
        let units = bytes.len() / usize::from(self.format / 8);
        conn.change_property(
            PropMode::REPLACE, window, property, self.kind, self.format, units.try_into()?, bytes,
        )?.check()?;
        Ok(())
    }
}

pub(super) struct Snapshot(Vec<Content>);

fn make_window(conn: &RustConnection, root: Window) -> PlatformResult<Window> {
    let window = conn.generate_id()?;
    let attributes = CreateWindowAux::new()
        .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY);
    conn.create_window(
        COPY_DEPTH_FROM_PARENT, window, root, 0, 0, 1, 1, 0,
        WindowClass::INPUT_OUTPUT, 0, &attributes,
    )?.check()?;
    Ok(window)
}

struct Owner {
    conn: Arc<RustConnection>,
    window: Window,
    worker: Option<JoinHandle<()>>,
}

impl Owner {
    fn claim(atoms: Arc<Atoms>, data: Vec<Content>) -> PlatformResult<Self> {
        let (conn, screen) = RustConnection::connect(None)?;
        let window = make_window(&conn, conn.setup().roots[screen].root)?;
        let conn = Arc::new(conn);
        let server = Arc::clone(&conn);
        let selection = atoms.CLIPBOARD;
        let worker = thread::Builder::new().name("retalk-x11-clipboard".into()).spawn(move || {
            serve(&server, window, &atoms, &data);
        })?;
        let owner = Self { conn, window, worker: Some(worker) };
        owner.conn.set_selection_owner(window, selection, CURRENT_TIME)?.check()?;
        if owner.conn.get_selection_owner(selection)?.reply()?.owner != window {
            return Err("could not own X11 CLIPBOARD".into());
        }
        Ok(owner)
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // DestroyNotify wakes the serving thread if ownership hasn't changed yet.
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

type Transfers = HashMap<(Window, Atom), (usize, usize)>;

fn respond(
    conn: &RustConnection, request: &SelectionRequestEvent, atoms: &Atoms,
    data: &[Content], transfers: &mut Transfers,
) -> PlatformResult<Atom> {
    let dest = request.requestor;
    let target = request.target;
    let prop = if request.property == NONE { target } else { request.property };
    if request.selection != atoms.CLIPBOARD {
        return Ok(NONE);
    }
    if target == atoms.TARGETS {
        let mut list = vec![atoms.TARGETS];
        list.extend(data.iter().map(|d| d.target));
        conn.change_property32(PropMode::REPLACE, dest, prop, AtomEnum::ATOM, &list)?.check()?;
    } else if let Some(index) = data.iter().position(|d| d.target == target) {
        let item = &data[index];
        let len = item.bytes.len();
        if len <= CHUNK {
            item.put(conn, dest, prop, 0..len)?;
        } else {
            let attrs = ChangeWindowAttributesAux::new()
                .event_mask(EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY);
            conn.change_window_attributes(dest, &attrs)?.check()?;
            conn.change_property32(
                PropMode::REPLACE, dest, prop, atoms.INCR, &[len.try_into()?],
            )?.check()?;
            transfers.insert((dest, prop), (index, 0));
        }
    } else {
        return Ok(NONE);
    }
    Ok(prop)
}

fn serve(conn: &RustConnection, window: Window, atoms: &Atoms, data: &[Content]) {
    let mut transfers = Transfers::new();
    while let Ok(event) = conn.wait_for_event() {
        match event {
            Event::SelectionClear(_) => break,
            Event::DestroyNotify(e) if e.window == window => break,
            Event::DestroyNotify(e) => transfers.retain(|(w, _), _| *w != e.window),
            Event::SelectionRequest(e) => {
                let property = respond(conn, &e, atoms, data, &mut transfers).unwrap_or(NONE);
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: e.time,
                    requestor: e.requestor,
                    selection: e.selection,
                    target: e.target,
                    property,
                };
                let _ = conn.send_event(false, e.requestor, EventMask::NO_EVENT, notify);
                let _ = conn.flush();
            }
            Event::PropertyNotify(e) if e.state == Property::DELETE => {
                let key = (e.window, e.atom);
                if let Some((index, start)) = transfers.remove(&key) {
                    let item = &data[index];
                    let end = (start + CHUNK).min(item.bytes.len());
                    // A final zero-length property terminates the INCR exchange.
                    if item.put(conn, e.window, e.atom, start..end).is_ok() && start != end {
                        transfers.insert(key, (index, end));
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) struct Clipboard {
    conn: RustConnection,
    window: Window,
    atoms: Arc<Atoms>,
    serving: Option<Owner>,
}

impl Clipboard {
    pub fn new() -> PlatformResult<Self> {
        let (conn, screen) = RustConnection::connect(None)?;
        let window = make_window(&conn, conn.setup().roots[screen].root)?;
        let atoms = Arc::new(Atoms::new(&conn)?.reply()?);
        Ok(Self { conn, window, atoms, serving: None })
    }

    pub fn owner(&self) -> PlatformResult<Window> {
        Ok(self.conn.get_selection_owner(self.atoms.CLIPBOARD)?.reply()?.owner)
    }

    fn next_event(&self, until: Instant) -> PlatformResult<Event> {
        loop {
            let remaining = until.checked_duration_since(Instant::now())
                .ok_or("X11 clipboard read timed out")?;
            if let Some(event) = self.conn.poll_for_event()? {
                return Ok(event);
            }
            let timeout = Timespec::try_from(remaining)?;
            let mut fds = [PollFd::new(self.conn.stream(), PollFlags::IN)];
            match poll(&mut fds, Some(&timeout)) {
                Err(rustix::io::Errno::INTR) => continue,
                result => { result?; }
            }
        }
    }

    fn read(&self, target: Atom) -> PlatformResult<Option<Content>> {
        let prop = self.atoms._RETALK_SELECTION;
        let until = Instant::now() + Duration::from_secs(2);
        self.conn.convert_selection(
            self.window, self.atoms.CLIPBOARD, target, prop, CURRENT_TIME,
        )?.check()?;
        loop {
            if let Event::SelectionNotify(e) = self.next_event(until)? {
                if e.requestor == self.window && e.target == target && e.selection == self.atoms.CLIPBOARD {
                    if e.property != prop {
                        return Ok(None);
                    }
                    break;
                }
            }
        }
        let mut bytes = Vec::new();
        let mut incremental = false;
        loop {
            if incremental {
                loop {
                    if let Event::PropertyNotify(e) = self.next_event(until)? {
                        if e.window == self.window && e.atom == prop && e.state == Property::NEW_VALUE {
                            break;
                        }
                    }
                }
            }
            let part = self.conn.get_property(
                true, self.window, prop, AtomEnum::ANY, 0, (MAX_BYTES / 4) as u32,
            )?.reply()?;
            if part.type_ == self.atoms.INCR && !incremental {
                incremental = true;
                continue;
            }
            if !matches!(part.format, 8 | 16 | 32) || part.bytes_after != 0
                || bytes.len() + part.value.len() > MAX_BYTES
            {
                return Err("invalid or oversized X11 clipboard data".into());
            }
            bytes.extend_from_slice(&part.value);
            if !incremental || part.value.is_empty() {
                return Ok(Some(Content {
                    target, kind: part.type_, format: part.format, bytes: bytes.into(),
                }));
            }
        }
    }

    pub fn snapshot(&self) -> PlatformResult<Snapshot> {
        let owner = self.owner()?;
        if owner == NONE {
            return Ok(Snapshot(Vec::new()));
        }
        let a = &self.atoms;
        let targets = match self.read(a.TARGETS)? {
            Some(list) if list.format == 32 => list.bytes.chunks_exact(4)
                .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]])).collect(),
            _ => vec![a.UTF8_STRING, AtomEnum::STRING.into()],
        };
        // ICCCM control targets can mutate the owning application's selection.
        let control = [
            NONE, a.TARGETS, a.TIMESTAMP, a.MULTIPLE, a.INCR, a.SAVE_TARGETS,
            a.DELETE, a.INSERT_SELECTION, a.INSERT_PROPERTY,
        ];
        let mut backup: Vec<Content> = Vec::new();
        let mut total = 0;
        for target in targets {
            if control.contains(&target) || backup.iter().any(|d| d.target == target) {
                continue;
            }
            if let Some(item) = self.read(target)? {
                total += item.bytes.len();
                if total > MAX_BYTES {
                    return Err("X11 clipboard backup too large".into());
                }
                backup.push(item);
            }
        }
        if backup.is_empty() || self.owner()? != owner {
            return Err("X11 clipboard could not be backed up consistently".into());
        }
        Ok(Snapshot(backup))
    }

    pub fn text(&self) -> PlatformResult<Option<String>> {
        let a = &self.atoms;
        for target in [a.UTF8_STRING, a.UTF8, a.PLAIN, AtomEnum::STRING.into()] {
            if let Some(item) = self.read(target)? {
                let text = if item.kind == u32::from(AtomEnum::STRING) {
                    item.bytes.iter().copied().map(char::from).collect()
                } else {
                    String::from_utf8(item.bytes.to_vec())?
                };
                return Ok((!text.is_empty()).then_some(text));
            }
        }
        Ok(None)
    }

    /// Re-publish the backup under a fresh XID. An empty string can cause
    /// desktop clipboard managers to restore old text in the middle of a probe.
    pub fn mark(&mut self, backup: &Snapshot) -> PlatformResult<Window> {
        if backup.0.is_empty() {
            return self.put_text("\u{2063}");
        }
        let server = Owner::claim(self.atoms.clone(), backup.0.clone())?;
        let id = server.window;
        self.serving = Some(server);
        Ok(id)
    }

    pub fn put_text(&mut self, text: &str) -> PlatformResult<Window> {
        let a = &self.atoms;
        let bytes: Arc<[u8]> = Arc::from(text.as_bytes());
        let mut data: Vec<_> = [a.UTF8_STRING, a.UTF8, a.PLAIN, a.TEXT].into_iter()
            .map(|target| Content {
                target,
                kind: if target == a.TEXT { a.UTF8_STRING } else { target },
                format: 8,
                bytes: bytes.clone(),
            }).collect();
        if text.is_ascii() {
            let string = AtomEnum::STRING.into();
            data.push(Content { target: string, kind: string, format: 8, bytes });
        }
        let server = Owner::claim(a.clone(), data)?;
        let id = server.window;
        self.serving = Some(server);
        Ok(id)
    }

    pub fn restore(&mut self, backup: Snapshot, expected: Window) -> PlatformResult<()> {
        // Do not replace a newer copy made while the application was pasting.
        if self.owner()? != expected {
            return Ok(());
        }
        if backup.0.is_empty() {
            self.conn.set_selection_owner(NONE, self.atoms.CLIPBOARD, CURRENT_TIME)?.check()?;
            self.serving = None;
        } else {
            self.serving = Some(Owner::claim(self.atoms.clone(), backup.0)?);
        }
        Ok(())
    }
}
