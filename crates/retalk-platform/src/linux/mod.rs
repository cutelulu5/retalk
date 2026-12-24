//! X11 desktop access. Event delivery and selection ownership use independent
//! connections so a client requesting the clipboard never waits on its own read.
mod atspi;
mod clipboard;
mod desktop;
mod events;
mod input;
mod keymap;
mod pixels;

use crate::{
    input::Edit, ActiveWindowInfo, HotkeySpec, InputSnapshot, PlatformBackend, PlatformEvent, PlatformResult, RgbaImage,
    ScreenPoint, ScreenRect,
};
use std::sync::{mpsc::Sender, Mutex};
use x11rb::{
    connection::Connection,
    protocol::{
        randr::ConnectionExt as _,
        res::{ClientIdMask, ClientIdSpec, ConnectionExt as _},
        xproto::{Atom, AtomEnum, ConnectionExt as _, ImageFormat, ImageOrder, Window},
    },
    rust_connection::RustConnection,
    NONE,
};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_ACTIVE_WINDOW,
        _NET_WM_NAME,
        _NET_WM_PID,
        _NET_CURRENT_DESKTOP,
        _NET_WORKAREA,
    }
}

pub(super) struct LinuxBackend {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    events: Mutex<Option<events::Listener>>,
    clipboard: Mutex<Option<clipboard::Clipboard>>,
}

impl LinuxBackend {
    pub fn new() -> PlatformResult<Self> {
        let (conn, screen) = RustConnection::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let atoms = Atoms::new(&conn)?.reply()?;
        Ok(Self {
            conn,
            root,
            atoms,
            events: Mutex::new(None),
            clipboard: Mutex::new(None),
        })
    }

    fn foreground(&self) -> PlatformResult<Window> {
        let property = self.conn.get_property(
            false, self.root, self.atoms._NET_ACTIVE_WINDOW, AtomEnum::WINDOW, 0, 1,
        )?.reply()?;
        property.value32().and_then(|mut v| v.next()).filter(|&id| id != NONE)
            .ok_or_else(|| "no active X11 window (_NET_ACTIVE_WINDOW)".into())
    }

    fn check_window(&self, win: &ActiveWindowInfo) -> PlatformResult<Window> {
        let id = self.foreground()?;
        if u64::from(id) != win.id {
            return Err("foreground X11 window changed".into());
        }
        Ok(id)
    }

    fn process_id(&self, window: Window) -> Option<u32> {
        let spec = ClientIdSpec { client: window, mask: ClientIdMask::LOCAL_CLIENT_PID };
        let pid = self.conn.res_query_client_ids(&[spec]).ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.ids.first()?.value.first().copied());
        pid.or_else(|| {
            self.conn.get_property(false, window, self.atoms._NET_WM_PID, AtomEnum::CARDINAL, 0, 1)
                .ok()?.reply().ok()?.value32()?.next()
        }).filter(|&pid| pid != 0)
    }

    fn property(&self, win: Window, atom: Atom) -> Vec<u8> {
        self.conn.get_property(false, win, atom, AtomEnum::ANY, 0, 65536)
            .ok().and_then(|c| c.reply().ok()).map(|p| p.value).unwrap_or_default()
    }

    fn scale(&self) -> f64 {
        desktop::scale_factor(&self.property(self.root, AtomEnum::RESOURCE_MANAGER.into()))
    }

    fn desktop_work_area(&self) -> Option<ScreenRect> {
        let cardinal = |name, offset, length| {
            self.conn.get_property(false, self.root, name, AtomEnum::CARDINAL, offset, length)
                .ok()?.reply().ok()
        };
        let index = cardinal(self.atoms._NET_CURRENT_DESKTOP, 0, 1)
            .and_then(|p| p.value32()?.next()).unwrap_or(0);
        let property = cardinal(self.atoms._NET_WORKAREA, index.checked_mul(4)?, 4)?;
        let mut v = property.value32()?;
        Some(ScreenRect { x: v.next()? as i32, y: v.next()? as i32, width: v.next()?, height: v.next()? })
    }
}

impl PlatformBackend for LinuxBackend {
    fn start_event_loop(&self, trigger: HotkeySpec, tx: Sender<PlatformEvent>) -> PlatformResult<()> {
        let mut listener = self.events.lock().map_err(|_| "X11 listener poisoned")?;
        if listener.is_some() {
            return Err("event loop already started".into());
        }
        *listener = Some(events::Listener::start(trigger, tx)?);
        Ok(())
    }

    fn get_active_window(&self) -> PlatformResult<ActiveWindowInfo> {
        let id = self.foreground()?;
        let geometry = self.conn.get_geometry(id)?.reply()?;
        let origin = self.conn.translate_coordinates(id, self.root, 0, 0)?.reply()?;
        let scale_factor = self.scale();
        let mut title = self.property(id, self.atoms._NET_WM_NAME);
        if title.is_empty() {
            title = self.property(id, AtomEnum::WM_NAME.into());
        }
        let rect = ScreenRect {
            x: i32::from(origin.dst_x),
            y: i32::from(origin.dst_y),
            width: u32::from(geometry.width),
            height: u32::from(geometry.height),
        };
        Ok(ActiveWindowInfo {
            id: u64::from(id),
            title: String::from_utf8_lossy(&title).trim_end_matches('\0').to_owned(),
            app_name: desktop::app_name(&self.property(id, AtomEnum::WM_CLASS.into())),
            rect: rect.logical(scale_factor),
            scale_factor,
        })
    }

    fn capture_window_image(&self, win: &ActiveWindowInfo) -> PlatformResult<RgbaImage> {
        let id = self.check_window(win)?;
        let g = self.conn.get_geometry(id)?.reply()?;
        let image = self.conn.get_image(ImageFormat::Z_PIXMAP, id, 0, 0, g.width, g.height, u32::MAX)?
            .reply()?;
        let setup = self.conn.setup();
        let format = setup.pixmap_formats.iter().find(|f| f.depth == image.depth)
            .ok_or("missing X11 pixmap format")?;
        let visual = setup.roots.iter().flat_map(|r| &r.allowed_depths)
            .flat_map(|d| &d.visuals).find(|v| v.visual_id == image.visual)
            .ok_or("missing X11 window visual")?;
        pixels::PixelFormat {
            bits_per_pixel: format.bits_per_pixel,
            scanline_pad: format.scanline_pad,
            little_endian: setup.image_byte_order == ImageOrder::LSB_FIRST,
            rgb_masks: [visual.red_mask, visual.green_mask, visual.blue_mask],
        }.decode_zpixmap(g.width, g.height, &image.data)
    }

    fn query_native_caret(&self, _win: &ActiveWindowInfo) -> Option<ScreenRect> {
        // X11 core has no text caret query. A pointer position would displace
        // the overlay, so let the coordinator use the OCR input anchor.
        None
    }

    fn get_monitor_work_area(&self, point: ScreenPoint) -> Option<ScreenRect> {
        let scale = self.scale();
        let monitor = self.conn.randr_get_monitors(self.root, true).ok()
            .and_then(|c| c.reply().ok()).and_then(|reply| {
                reply.monitors.into_iter().map(|m| ScreenRect {
                    x: i32::from(m.x), y: i32::from(m.y),
                    width: u32::from(m.width), height: u32::from(m.height),
                }).filter(|r| r.width > 0 && r.height > 0)
                  .min_by_key(|r| desktop::distance(point, r.logical(scale)))
            }).or_else(|| {
                let g = self.conn.get_geometry(self.root).ok()?.reply().ok()?;
                Some(ScreenRect {
                    width: u32::from(g.width), height: u32::from(g.height),
                    ..ScreenRect::default()
                })
            })?;
        let area = self.desktop_work_area().and_then(|a| desktop::intersection(monitor, a));
        Some(area.unwrap_or(monitor).logical(scale))
    }

    fn set_preview_key_grab(&self, enabled: bool) -> PlatformResult<()> {
        let mut events = self.events.lock().map_err(|_| "X11 listener poisoned")?;
        match events.as_mut() {
            Some(listener) => listener.preview(enabled),
            None if !enabled => Ok(()),
            None => Err("event loop not started".into()),
        }
    }

    fn probe_input_draft(&self, win: &ActiveWindowInfo) -> PlatformResult<InputSnapshot> {
        let id = self.check_window(win)?;
        if let Some(pid) = self.process_id(id) {
            if let Some(input) = atspi::probe(pid, win)? {
                self.check_window(win)?;
                return Ok(input);
            }
        }
        let text = self.edit(win, Edit::Probe)?.unwrap_or_default();
        Ok(InputSnapshot { text, ..Default::default() })
    }

    fn apply_reply_text(
        &self,
        win: &ActiveWindowInfo,
        text: &str,
        original: Option<&str>,
    ) -> PlatformResult<()> {
        self.edit(win, Edit::Paste { text, original }).map(|_| ())
    }
}
