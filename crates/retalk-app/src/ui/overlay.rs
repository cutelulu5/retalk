#[cfg(test)]
mod tests;

use super::{brand, medium, rgb, role_picker, setup, ACCENT, BORDER, CANVAS, ERROR, INK, INPUT_BORDER, MUTED};
use eframe::egui::{
    self, vec2, Align, Align2, FontId, Layout, Rect, RichText, Sense,
    Stroke, StrokeKind, Ui, UiBuilder, ViewportCommand,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use retalk_app::coordinator::{Coordinator, Phase, Preview, OVERLAY_SIZE};
use retalk_core::RelationshipRole;
use retalk_platform::{PlatformResult, ScreenPoint};
use tokio::{sync::watch, task::JoinHandle};

#[derive(Default, PartialEq, Eq)]
pub enum Next {
    #[default]
    Wait,
    Settings,
    Quit,
    Accept,
    Regenerate,
    Cancel,
}

/// Create only when a preview is visible. The main thread reuses eframe's
/// native event loop; while idle there is no window, GL surface or frame timer.
pub fn show(
    coordinator: &Coordinator,
    position: ScreenPoint,
    mut requests: watch::Receiver<crate::DesktopRequest>,
) -> PlatformResult<Next> {
    let viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_active(false)
        // Override-redirect windows have no WM resize handles.
        .with_resizable(true)
        .with_min_inner_size([420.0, 180.0])
        .with_window_type(egui::X11WindowType::Tooltip)
        .with_inner_size([OVERLAY_SIZE.0 as f32, OVERLAY_SIZE.1 as f32])
        .with_position([position.x as f32, position.y as f32]);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        run_and_return: true,
        ..Default::default()
    };
    let mut next = Next::Wait;
    let result = &mut next;
    eframe::run_native("ReTalk", options, Box::new(move |cc| {
        no_activate(cc.window_handle().map_err(|_| "无法获取浮窗句柄")?.as_raw())?;
        setup(&cc.egui_ctx);
        let view = coordinator.subscribe();
        let mut changes = view.clone();
        let ctx = cc.egui_ctx.clone();
        let repaint = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = requests.changed() => {
                        // The desktop loop consumes the request after the overlay closes.
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                        return;
                    }
                    changed = changes.changed() => {
                        ctx.request_repaint();
                        if changed.is_err() { return; }
                    }
                }
            }
        });
        Ok(Box::new(Overlay { coordinator, view, repaint, position, sizing: Sizing::default(), next: result }))
    })).map_err(|err| format!("无法打开预览浮窗，{err}"))?;
    Ok(next)
}

// with_active(false) controls initial activation only. Keep clicks on the
// role picker from moving the keyboard focus out of the chat application.
fn no_activate(handle: RawWindowHandle) -> PlatformResult<()> {
    #[cfg(target_os = "linux")]
    {
        use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt};
        let window = match handle {
            RawWindowHandle::Xlib(h) => u32::try_from(h.window)?,
            RawWindowHandle::Xcb(h) => h.window.get(),
            _ => return Err("浮窗需要 X11 会话".into()),
        };
        let (conn, _) = x11rb::connect(None)?;
        conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().override_redirect(1u32))?.check()?;
    }
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
        let RawWindowHandle::Win32(h) = handle else { return Err("无法获取 Win32 浮窗".into()) };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        // SAFETY: the HWND belongs to the still-hidden eframe root on this
        // thread. Only non-activating extended styles are changed.
        unsafe {
            let old = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let style = (old | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
            SetWindowLongW(hwnd, GWL_EXSTYLE, style as i32);
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 == 0 {
                return Err("无法设置无焦点浮窗".into());
            }
            SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED)?;
        }
    }
    Ok(())
}

struct Overlay<'a> {
    coordinator: &'a Coordinator,
    view: watch::Receiver<Preview>,
    repaint: JoinHandle<()>,
    position: ScreenPoint,
    sizing: Sizing,
    next: &'a mut Next,
}

impl Drop for Overlay<'_> {
    fn drop(&mut self) {
        self.repaint.abort();
    }
}

impl eframe::App for Overlay<'_> {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let state = self.view.borrow_and_update().clone();
        if !state.visible() || self.view.has_changed().is_err() {
            // Windows processes Close on the next repaint. Hiding the
            // native window first suppresses that repaint and stalls reuse.
            #[cfg(not(windows))]
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            self.coordinator.cancel();
            return;
        }
        if self.position != state.position {
            self.position = state.position;
            self.sizing = Sizing::default();
        }
        let mut role = state.role.clone();
        let (next, height, drag) = preview_card(ctx, &state, &mut role);
        self.sizing.update(ctx, &state, height, drag);
        match next {
            Next::Accept => self.coordinator.accept(),
            Next::Regenerate => self.coordinator.regenerate(),
            Next::Cancel => self.coordinator.cancel(),
            Next::Settings | Next::Quit => {
                *self.next = next;
                self.coordinator.cancel();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Next::Wait if role != state.role => self.coordinator.choose_role(role),
            Next::Wait => {}
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
}

const HEADER: f32 = 54.0;
const FOOTER: f32 = 56.0;
const INSET: f32 = 18.0;
#[derive(Default)]
struct Sizing {
    last: Option<Rect>,
    manual: Option<Rect>,
    #[cfg(target_os = "linux")]
    gesture: Option<ResizeGesture>,
}

struct Drag {
    edges: egui::Vec2,
    pointer: egui::Pos2,
}

// X11 stops forwarding motion when the pointer leaves this non-activating
// tooltip. Sample root coordinates only while a resize handle is held.
#[cfg(target_os = "linux")]
struct ResizeGesture {
    conn: x11rb::rust_connection::RustConnection,
    root: u32,
    edges: egui::Vec2,
    offset: egui::Vec2,
}

#[cfg(target_os = "linux")]
impl ResizeGesture {
    fn start(d: &Drag, rect: Rect) -> Option<Self> {
        use x11rb::connection::Connection;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[screen].root;
        let edge = egui::pos2(
            if d.edges.x > 0. { rect.width() } else { 0. },
            if d.edges.y > 0. { rect.height() } else { 0. },
        );
        Some(Self { conn, root, edges: d.edges, offset: edge - d.pointer })
    }

    fn sample(&self, ctx: &egui::Context, rect: Rect) -> Option<Drag> {
        use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};
        let pos = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        if !pos.mask.contains(KeyButMask::BUTTON1) { return None; }
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
        let absolute = vec2(pos.root_x as f32, pos.root_y as f32) / ctx.pixels_per_point();
        let pointer = (absolute + self.offset - rect.min.to_vec2()).to_pos2();
        Some(Drag { edges: self.edges, pointer })
    }
}

impl Sizing {
    fn update(&mut self, ctx: &egui::Context, state: &Preview, height: f32, drag: Option<Drag>) {
        let anchor = egui::pos2(state.position.x as f32, state.position.y as f32);
        let area = match state.work_area {
            Some(a) => Rect::from_min_size(egui::pos2(a.x as f32, a.y as f32),
                vec2(a.width as f32, a.height as f32)),
            None => Rect::from_min_size(anchor, vec2(960.0, 800.0)),
        };
        #[cfg(target_os = "linux")]
        let drag = if let Some(rect) = self.last {
            if self.gesture.is_none() {
                self.gesture = drag.as_ref().and_then(|d| ResizeGesture::start(d, rect));
            }
            if let Some(active) = &self.gesture {
                let current = active.sample(ctx, rect);
                if current.is_none() { self.gesture = None; }
                current
            } else { drag }
        } else { drag };
        let target = self.layout(anchor, area, height, drag);
        if self.last.is_none_or(|r| r.size() != target.size()) {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(target.size()));
        }
        if self.last.is_none_or(|r| r.min != target.min) {
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(target.min));
        }
        self.last = Some(target);
    }

    fn layout(&mut self, anchor: egui::Pos2, area: Rect, height: f32, drag: Option<Drag>) -> Rect {
        if let (Some(mut r), Some(d)) = (self.last, drag) {
            let p = r.min + d.pointer.to_vec2();
            if d.edges.x > 0.0 {
                r.max.x = p.x.max(r.min.x + 420.0).min(area.right());
            } else if d.edges.x < 0.0 {
                r.min.x = p.x.min(r.max.x - 420.0).max(area.left());
            }
            if d.edges.y > 0.0 {
                r.max.y = p.y.max(r.min.y + 180.0).min(area.bottom());
            } else if d.edges.y < 0.0 {
                r.min.y = p.y.min(r.max.y - 180.0).max(area.top());
            }
            self.manual = Some(r);
        }
        if let Some(r) = self.manual { return r; }

        // Measure the same wrapped galley that was painted. Keep any extra
        // width after reflow so a paragraph cannot alternate between sizes.
        let base = vec2(OVERLAY_SIZE.0 as f32, OVERLAY_SIZE.1 as f32);
        let width = if height > 8.0 * 26.0 { 640.0 } else { base.x };
        let width = self.last.map_or(width, |r| width.max(r.width()));
        let wanted = vec2(width, (HEADER + FOOTER + 10.0 + height).ceil());
        let size = wanted.min(area.size() * 0.72).max(base).min(area.size().max(vec2(420.0, 180.0)));
        let origin = anchor.min(area.max - size).max(area.min);
        Rect::from_min_size(origin, size)
    }
}

fn handles(ui: &mut Ui, card: Rect) -> Option<Drag> {
    use egui::CursorIcon::{ResizeHorizontal, ResizeNwSe, ResizeVertical};
    let mut drag = None;
    for (index, (edges, center, size, cursor)) in [
        (vec2(-1., 0.), card.left_center(), vec2(8., card.height()), ResizeHorizontal),
        (vec2(1., 0.), card.right_center(), vec2(8., card.height()), ResizeHorizontal),
        (vec2(0., -1.), card.center_top(), vec2(card.width(), 12.), ResizeVertical),
        (vec2(0., 1.), card.center_bottom(), vec2(card.width(), 12.), ResizeVertical),
        (vec2(-1., -1.), card.left_top() + vec2(9., 9.), vec2(18., 18.), ResizeNwSe),
        (vec2(1., 1.), card.right_bottom() - vec2(9., 9.), vec2(18., 18.), ResizeNwSe),
    ].into_iter().enumerate() {
        let response = ui.interact(Rect::from_center_size(center, size), ui.id().with(("resize", index)),
            Sense::drag()).on_hover_and_drag_cursor(cursor);
        if response.dragged() {
            if let Some(pointer) = response.interact_pointer_pos() {
                drag = Some(Drag { edges, pointer });
            }
        }
        if index == 5 {
            let color = if response.hovered() || response.dragged() { ACCENT } else { MUTED };
            for n in [11., 15.] {
                let corner = card.right_bottom();
                ui.painter().line_segment([corner - vec2(n, 7.), corner - vec2(7., n)], (1., color));
            }
        }
    }
    drag
}


fn preview_card(ctx: &egui::Context, state: &Preview, role: &mut RelationshipRole) -> (Next, f32, Option<Drag>) {
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        ui.spacing_mut().interact_size.y = 28.0;
        let card = ui.max_rect();
        let content = card.shrink2(vec2(INSET, 0.0));
        let top = content.with_max_y(card.top() + HEADER);
        let bottom = content.with_min_y(card.bottom() - FOOTER);
        let body = Rect::from_min_max(top.left_bottom(), bottom.right_top() - vec2(0.0, 10.0));
        let painter = ui.painter();
        painter.rect(card, 16, egui::Color32::WHITE, (1.0, INPUT_BORDER), StrokeKind::Inside);
        painter.hline(content.x_range(), painter.round_to_pixel_center(bottom.top()), (1.0, BORDER));

        let next = header(&mut ui.new_child(UiBuilder::new().max_rect(top)), state, role);
        let height = message(ui, body, state);
        let row = UiBuilder::new().max_rect(bottom).layout(Layout::left_to_right(Align::Center));
        let action = shortcuts(&mut ui.new_child(row), state);
        (if action == Next::Wait { next } else { action }, height, handles(ui, card))
    }).inner
}

fn header(ui: &mut Ui, state: &Preview, role: &mut RelationshipRole) -> Next {
    let mut next = Next::Wait;
    let failed = state.phase == Phase::Error;
    egui::containers::Sides::new().height(HEADER).shrink_left().show(ui, |ui| {
        brand(ui, 26.0);
        let label = if failed { "暂未完成" } else if state.polish { "润色草稿" } else { "预测回复" };
        ui.label(RichText::new(label).font(medium(15.0)).color(INK));
        if !state.contact.is_empty() {
            let (dot, _) = ui.allocate_exact_size(vec2(4.0, 16.0), Sense::hover());
            let active = state.profile_active;
            ui.painter().circle_filled(dot.center(), if active { 2.5 } else { 1.5 },
                if active { ACCENT } else { rgb(0x9CADB0) });
            let name = state.contact.replace(['\r', '\n'], " ");
            let response = ui.add(egui::Label::new(RichText::new(name).size(14.0).color(MUTED)).truncate());
            if !state.profile_status.is_empty() { response.on_hover_text(&state.profile_status); }
        }
    }, |ui| {
        let (rect, button) = ui.allocate_exact_size(vec2(26.0, 28.0), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "更多"));
        let color = if button.hovered() || button.has_focus() { ACCENT } else { MUTED };
        for offset in [-6.0, 0.0, 6.0] {
            ui.painter().circle_filled(rect.center() + vec2(offset, 0.0), 1.65, color);
        }
        egui::Popup::menu(&button).align(egui::RectAlign::BOTTOM_END)
            .gap(4.0).width(if state.profile_status.is_empty() { 116.0 } else { 156.0 }).show(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if !state.profile_status.is_empty() {
                    ui.label(RichText::new(&state.profile_status).size(12.5).color(MUTED));
                    ui.separator();
                }
                if ui.button("设置").clicked() { next = Next::Settings; }
                if ui.button("退出 ReTalk").clicked() { next = Next::Quit; }
            });
        if !failed || state.can_retry {
            role_picker(ui, role, &state.identities);
        }
    });
    next
}

fn message(ui: &mut Ui, rect: Rect, state: &Preview) -> f32 {
    let scroll = rect.with_max_x(rect.right() + 12.0);
    let loading = state.text.is_empty();
    let mut body = ui.new_child(UiBuilder::new().max_rect(scroll));
    body.set_clip_rect(scroll);
    egui::ScrollArea::vertical().auto_shrink([false, false])
        .id_salt(state.phase == Phase::Error)
        .stick_to_bottom(state.phase == Phase::Streaming)
        .show(&mut body, |ui| {
            ui.set_width(rect.width());
            // Keep the text's first baseline stable while streaming, including
            // the transition from a spinner to the first visible characters.
            if loading {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(15.0).color(ACCENT));
                    ui.colored_label(MUTED, if state.polish { "正在润色…" } else { "正在拟回复…" });
                });
            } else {
                let color = if state.phase == Phase::Error { ERROR } else { INK };
                let text = RichText::new(&state.text).color(color).size(17.0).line_height(Some(26.0));
                ui.add(egui::Label::new(text).wrap());
            }
        }).content_size.y
}

/// Keyboard hints and mouse actions share a hit target and the same driver.
fn action(ui: &mut Ui, label: &str, key: &str, primary: bool) -> bool {
    let key_width = if key == "Ctrl+R" { 52.0 } else { 33.0 };
    let width = if primary { 126.0 } else if key == "Esc" { 78.0 } else { 115.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let p = ui.painter();
    let white = egui::Color32::WHITE;
    let focus = response.has_focus() || response.hovered();
    let fg = if primary { white } else if focus { ACCENT } else { MUTED };
    if primary {
        p.rect_filled(rect, 10, ACCENT);
    }
    if focus {
        p.rect_stroke(rect.expand(1.5), 11, (1.0, ACCENT), StrokeKind::Inside);
    }
    let left = rect.left_center() + vec2(if primary { 13.0 } else { 4.0 }, 0.0);
    p.text(left, Align2::LEFT_CENTER, label, medium(14.0), fg);
    let center = rect.right_center() - vec2(key_width / 2.0 + if primary { 11.0 } else { 5.0 }, 0.0);
    let key_rect = Rect::from_center_size(center, vec2(key_width, 21.0));
    let (fill, edge) = if primary {
        (rgb(0x188879), rgb(0x51A89A))
    } else {
        (CANVAS, BORDER)
    };
    p.rect(key_rect, 5, fill, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    p.text(center, Align2::CENTER_CENTER, key, FontId::proportional(12.0), fg);
    response.clicked()
}

fn shortcuts(ui: &mut Ui, state: &Preview) -> Next {
    if state.phase == Phase::Error && !state.can_retry {
        // The chat now owns Esc and Ctrl+R. Do not advertise shortcuts that
        // could dismiss the user's conversation or act on a different window.
        let close = ui.button("关闭").clicked();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new("稍后自动关闭").small().color(MUTED));
        });
        return if close { Next::Cancel } else { Next::Wait };
    }
    let mut next = Next::Wait;
    ui.spacing_mut().item_spacing.x = 12.0;
    if action(ui, "取消", "Esc", false) {
        next = Next::Cancel;
    }
    if action(ui, "换一版", "Ctrl+R", false) {
        next = Next::Regenerate;
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if state.phase == Phase::Ready {
            let label = if state.polish { "替换原文" } else { "填入回复" };
            if action(ui, label, "Tab", true) {
                next = Next::Accept;
            }
        } else if state.phase == Phase::Streaming && !state.text.is_empty() {
            ui.add(egui::Spinner::new().size(15.0).color(ACCENT));
            ui.colored_label(MUTED, "生成中");
        }
    });
    next
}
