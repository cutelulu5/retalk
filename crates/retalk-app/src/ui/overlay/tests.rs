use super::*;
use egui::{epaint::TextShape, Event, FullOutput, Pos2, RawInput, Shape, ViewportId};

fn interact(ctx: &egui::Context, state: &Preview, scale: f32, events: Vec<Event>)
    -> (FullOutput, Next, RelationshipRole)
{
    let size = vec2(OVERLAY_SIZE.0 as f32, OVERLAY_SIZE.1 as f32);
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        focused: false,
        events,
        ..Default::default()
    };
    input.viewports.get_mut(&ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
    let mut next = Next::Wait;
    let mut role = state.role.clone();
    let output = ctx.run(input, |ctx| next = preview_card(ctx, state, &mut role));
    (output, next, role)
}

fn render(ctx: &egui::Context, state: &Preview, scale: f32, events: Vec<Event>) -> FullOutput {
    interact(ctx, state, scale, events).0
}

#[test]
fn role_and_more_menus_respond_to_clicks_with_the_chat_still_focused() {
    let state = Preview { phase: Phase::Ready, contact: "陈经理".into(), ..Default::default() };
    for item in ["甲方", "设置", "退出 ReTalk"] {
        let ctx = egui::Context::default();
        setup(&ctx);
        let click = |pos| {
            let pointer = |pressed| vec![Event::PointerMoved(pos), Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
            }];
            render(&ctx, &state, 1.75, pointer(true));
            interact(&ctx, &state, 1.75, pointer(false))
        };
        let initial = render(&ctx, &state, 1.75, vec![]);
        let menu = if item == "甲方" {
            text(&initial, "自动").0.visual_bounding_rect().center()
        } else {
            egui::pos2(449.0, HEADER / 2.0)
        };
        click(menu);
        let open = render(&ctx, &state, 1.75, vec![]);
        let choice = text(&open, item).0.visual_bounding_rect();
        assert!(choice.bottom() < OVERLAY_SIZE.1 as f32);
        let (_, next, role) = click(choice.center());
        match item {
            "甲方" => assert_eq!(role, RelationshipRole::Client),
            "设置" => assert!(next == Next::Settings),
            _ => assert!(next == Next::Quit),
        }
    }
}

fn text<'a>(output: &'a FullOutput, label: &str) -> (&'a TextShape, Rect) {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        Shape::Text(t) if t.galley.text() == label => Some((t, shape.clip_rect)),
        _ => None,
    }).unwrap_or_else(|| panic!("missing label {label}"))
}

#[test]
fn long_replies_do_not_clip_keycaps_or_displace_the_role_picker() {
    assert_eq!(OVERLAY_SIZE, (480, 204));
    for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
        let ctx = egui::Context::default();
        setup(&ctx);
        let mut state = Preview {
            can_retry: true,
            contact: "产品研发与设计讨论组 · 姓名很长的联系人".repeat(3),
            text: "周五可以交付，我会提前把初稿发给你。\n".repeat(30),
            ..Default::default()
        };
        for (phase, polish) in [(Phase::Streaming, false), (Phase::Ready, true), (Phase::Error, true)] {
            state.phase = phase;
            state.polish = polish;
            let output = render(&ctx, &state, scale, vec![]);
            assert_eq!(output.pixels_per_point, scale);
            let (name, _) = text(&output, &state.contact);
            assert!(name.galley.elided && name.galley.rows.len() == 1);
            assert!(name.visual_bounding_rect().right() < text(&output, "自动").0.pos.x);
            let (_, clip) = text(&output, &state.text);
            assert!(clip.top() >= HEADER && clip.bottom() <= 204.0 - FOOTER);
            let mut labels = vec!["Esc", "取消", "Ctrl+R", "换一版"];
            if phase == Phase::Ready {
                labels.extend(["Tab", "替换原文"]);
            } else {
                assert!(!output.shapes.iter().any(|s| matches!(&s.shape,
                    Shape::Text(t) if t.galley.text() == "Tab")));
            }
            for key in labels {
                let (t, clip) = text(&output, key);
                let bounds = t.visual_bounding_rect();
                assert!(clip.contains_rect(bounds), "{key} at {scale}x: {bounds:?}");
                assert!(bounds.top() > 148.0 && bounds.bottom() < 204.0);
            }
            for key in ["Tab", "Esc", "Ctrl+R"] {
                if key == "Tab" && phase != Phase::Ready { continue; }
                let bounds = text(&output, key).0.visual_bounding_rect();
                let cap = output.shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::Rect(r) if r.corner_radius.nw == 5 && r.rect.contains_rect(bounds) => Some(r),
                    _ => None,
                }).expect("key text must fit its own keycap");
                assert!(cap.rect.top() >= 160.0 && cap.rect.bottom() <= 194.0);
                assert_eq!(cap.fill, if key == "Tab" { rgb(0x188879) } else { CANVAS });
            }
        }
    }
}

#[test]
fn wheel_scrolls_only_the_message() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let state = Preview {
        phase: Phase::Ready,
        role: RelationshipRole::Client,
        text: "这是一条可滚动的长回复。\n".repeat(30),
        ..Default::default()
    };
    let before = render(&ctx, &state, 1.75, vec![]);
    render(&ctx, &state, 1.75, vec![
        Event::PointerMoved(egui::pos2(220.0, 100.0)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, -90.0),
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    let after = render(&ctx, &state, 1.75, vec![]);
    assert!(text(&after, &state.text).0.pos.y < text(&before, &state.text).0.pos.y);
    for fixed in ["预测回复", "甲方", "填入回复", "Esc", "Ctrl+R"] {
        assert_eq!(text(&before, fixed).0.pos, text(&after, fixed).0.pos);
    }
}

#[test]
fn mouse_actions_match_shortcuts_without_focusing_or_accepting_partial_text() {
    for (phase, label, expected) in [
        (Phase::Ready, "替换原文", Next::Accept),
        (Phase::Ready, "填入回复", Next::Accept),
        (Phase::Streaming, "换一版", Next::Regenerate),
        (Phase::Error, "关闭", Next::Cancel),
    ] {
        let ctx = egui::Context::default();
        setup(&ctx);
        let state = Preview {
            phase,
            text: "本地示例".into(),
            polish: label == "替换原文",
            ..Default::default()
        };
        let initial = render(&ctx, &state, 1.0, vec![]);
        if phase == Phase::Error {
            assert!(!initial.shapes.iter().any(|s| matches!(&s.shape, Shape::Text(t)
                if matches!(t.galley.text(), "Esc" | "Ctrl+R" | "Tab" | "自动"))));
        }
        let pos = text(&initial, label).0.visual_bounding_rect().center();
        let click = |pressed| vec![Event::PointerMoved(pos), Event::PointerButton {
            pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
        }];
        render(&ctx, &state, 1.0, click(true));
        assert!(interact(&ctx, &state, 1.0, click(false)).1 == expected);
    }
}
