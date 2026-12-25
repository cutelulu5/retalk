mod fonts;
pub mod overlay;
pub mod settings;

use eframe::egui::{self, vec2, Color32, FontId, Rect, RichText, Stroke, TextStyle, Ui};
use retalk_core::RelationshipRole;

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const ACCENT: Color32 = rgb(0x08796B);
const MUTED: Color32 = rgb(0x637478);
const INK: Color32 = rgb(0x192C30);
const ERROR: Color32 = rgb(0xB63B42);
const PALE: Color32 = rgb(0xE2F6EF);
const CANVAS: Color32 = rgb(0xF3F7F7);
const BORDER: Color32 = rgb(0xE3EBEB);
const INPUT_BORDER: Color32 = rgb(0xD1DEDF);
const FIELD_HEIGHT: f32 = 36.0;

fn medium(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("medium".into()))
}

/// The small speech bubble and sparkle from the application icon, in points.
fn brand(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let s = size / 32.0;
    let pt = |x, y| rect.min + vec2(x, y) * s;
    p.rect_filled(rect, (9.0 * s) as u8, ACCENT);
    p.rect_filled(Rect::from_min_max(pt(5.5, 8.0), pt(25.0, 23.0)), (5.0 * s) as u8, Color32::WHITE);
    p.add(egui::Shape::convex_polygon(
        vec![pt(9.0, 21.0), pt(9.0, 26.0), pt(16.0, 21.0)], Color32::WHITE, Stroke::NONE,
    ));
    for (y, end) in [(13.0, 15.0), (17.5, 20.0)] {
        p.line_segment([pt(10.0, y), pt(end, y)], (1.8 * s, ACCENT));
    }
    p.circle_filled(pt(23.5, 8.5), 6.5 * s, ACCENT);
    for dir in [-1.0, 1.0] {
        p.add(egui::Shape::convex_polygon(vec![
            pt(23.5, 8.5 + dir * 5.5), pt(25.0, 8.5 + dir * 1.5),
            pt(23.5, 8.5 - dir * 1.5), pt(22.0, 8.5 + dir * 1.5),
        ], rgb(0xABF5CC), Stroke::NONE));
        p.add(egui::Shape::convex_polygon(vec![
            pt(23.5 + dir * 5.5, 8.5), pt(23.5 + dir * 1.5, 10.0),
            pt(23.5 - dir * 1.5, 8.5), pt(23.5 + dir * 1.5, 7.0),
        ], rgb(0xABF5CC), Stroke::NONE));
    }
}

fn setup(ctx: &egui::Context) {
    fonts::install(ctx);
    ctx.set_theme(egui::Theme::Light);
    ctx.style_mut_of(egui::Theme::Light, |style| {
        let visuals = &mut style.visuals;
        visuals.override_text_color = Some(INK);
        visuals.weak_text_color = Some(MUTED);
        visuals.panel_fill = Color32::WHITE;
        visuals.window_fill = Color32::WHITE;
        visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
        visuals.menu_corner_radius = 10.into();
        visuals.text_edit_bg_color = Some(Color32::WHITE);
        visuals.selection.bg_fill = rgb(0xC5EDE5);
        visuals.selection.stroke = Stroke::new(1.5_f32, ACCENT);
        visuals.text_cursor.stroke.color = ACCENT;
        visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_stroke = visuals.window_stroke;
        widgets.inactive = egui::style::WidgetVisuals {
            bg_fill: Color32::WHITE,
            weak_bg_fill: Color32::WHITE,
            bg_stroke: Stroke::new(1.0_f32, INPUT_BORDER),
            fg_stroke: Stroke::new(1.5_f32, INK),
            corner_radius: 9.into(),
            expansion: 0.0,
        };
        widgets.hovered = egui::style::WidgetVisuals {
            bg_stroke: Stroke::new(1.0_f32, ACCENT),
            ..widgets.inactive
        };
        widgets.active = egui::style::WidgetVisuals {
            bg_stroke: Stroke::new(1.5_f32, ACCENT),
            ..widgets.hovered
        };
        widgets.open = widgets.active;
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(11.0, 5.0);
        style.spacing.interact_size.y = FIELD_HEIGHT;
        style.spacing.scroll.bar_width = 5.0;
        style.spacing.scroll.floating_width = 3.0;
        style.spacing.scroll.floating_allocated_width = 0.0;
        style.spacing.scroll.dormant_handle_opacity = 0.25;
        style.animation_time = 0.14;
        for (kind, size) in [
            (TextStyle::Body, 14.5),
            (TextStyle::Button, 14.0),
            (TextStyle::Small, 13.0),
        ] {
            style.text_styles.insert(kind, FontId::proportional(size));
        }
        style.text_styles.insert(TextStyle::Heading, medium(17.0));
    });
}

fn role_name(role: &RelationshipRole) -> &'static str {
    match role {
        RelationshipRole::Auto => "自动",
        RelationshipRole::Client => "甲方",
        RelationshipRole::Leader => "领导",
        RelationshipRole::Vendor => "乙方",
        RelationshipRole::Colleague => "同事",
        RelationshipRole::Custom(_) | RelationshipRole::Named(_) => "自定义",
    }
}

fn picker(ui: &mut Ui, id: &str, label: &str, width: f32, choices: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        let compact = ui.spacing().interact_size.y < FIELD_HEIGHT;
        if compact {
            let w = &mut ui.visuals_mut().widgets;
            w.inactive.weak_bg_fill = CANVAS;
            w.inactive.bg_stroke = Stroke::NONE;
            w.hovered.weak_bg_fill = CANVAS;
        }
        ui.spacing_mut().button_padding = vec2(11.0, if compact { 4.0 } else { 8.0 });
        ui.spacing_mut().icon_width = 12.0;
        egui::ComboBox::from_id_salt(id)
            .height(if compact { 120.0 } else { 240.0 })
            .width(width)
            .selected_text(RichText::new(label).size(if compact { 13.0 } else { 14.0 }))
            .icon(|ui, rect, _, open| {
                let center = rect.center();
                let dy = if open { -1.75 } else { 1.75 };
                ui.painter().add(egui::Shape::line(vec![
                    center + vec2(-3.5, -dy), center + vec2(0.0, dy), center + vec2(3.5, -dy),
                ], Stroke::new(1.5_f32, MUTED)));
            })
            .show_ui(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                choices(ui);
            });
    });
}

fn role_picker(ui: &mut Ui, role: &mut RelationshipRole, identities: &[(String, String)]) {
    let width = if ui.spacing().interact_size.y < FIELD_HEIGHT { 78.0 } else { 92.0 };
    let label = match role {
        RelationshipRole::Named(id) => identities.iter().find(|(key, _)| key == id)
            .map_or("自动", |(_, name)| name.as_str()),
        _ => role_name(role),
    };
    let short = if label.chars().count() > 6 {
        format!("{}…", label.chars().take(5).collect::<String>())
    } else { label.to_owned() };
    let width = if identities.is_empty() { width } else { 126.0 };
    picker(ui, "role", &short, width, |ui| {
        ui.set_max_width(220.);
        for (id, name) in identities {
            ui.selectable_value(role, RelationshipRole::Named(id.clone()), name.as_str());
        }
        for choice in retalk_app::coordinator::ROLES {
            let name = role_name(&choice);
            ui.selectable_value(role, choice, name);
        }
    });
}
