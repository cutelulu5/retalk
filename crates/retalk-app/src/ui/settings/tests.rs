use super::*;
use eframe::{egui::{Event, PointerButton, RawInput, Rect, Shape}, App};
use retalk_core::ProviderConfig;

fn settings(saved: &mut Option<AppConfig>) -> Settings<'_> {
    Settings {
        page: Page::Model,
        form: Form::new(AppConfig::default()),
        show_key: false,
        models: vec![],
        status: None,
        busy: None,
        saved,
        #[cfg(target_os = "linux")]
        autostart: autostart::Autostart::read(tempfile::tempdir().unwrap().path()),
    }
}

#[tokio::test]
async fn relaunch_restores_and_focuses_the_existing_settings_window() {
    let ctx = egui::Context::default();
    let (tx, requests) = watch::channel(());
    tx.send_replace(());
    drop(tx);
    focus_on_relaunch(ctx.clone(), requests).await;
    let output = ctx.run(RawInput::default(), |_| {});
    let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
    assert!(commands.contains(&ViewportCommand::Minimized(false)));
    assert!(commands.contains(&ViewportCommand::Focus));
    assert!(!commands.contains(&ViewportCommand::Close));
}

#[test]
fn presets_change_only_the_connection_and_clear_stale_results() {
    let ctx = egui::Context::default();
    let mut saved = None;
    let mut page = settings(&mut saved);
    page.form.provider_mut().temperature = 0.75;
    page.form.provider_mut().api_key_ref = "env://OLD_REFERENCE".into();
    page.form.key.push_str("sk-only-in-the-editor");
    let id = page.form.config.active_provider_id.clone();
    let other = ProviderConfig { id: "other".into(), ..Default::default() };
    page.form.config.providers.push(other.clone());
    for preset in PRESETS {
        page.models.push("old-model".into());
        page.status = Some((ACCENT, "连接成功".into()));
        page.show_key = true;
        page.apply_preset(&ctx, preset);
        let provider = page.form.config.active_provider().unwrap();
        assert_eq!(provider.id, id);
        assert_eq!(provider.name, preset.name);
        assert_eq!(provider.base_url, preset.base_url);
        assert_eq!(provider.model, preset.model);
        assert_eq!(provider.temperature, 0.75);
        assert_eq!(page.form.config.providers[1], other);
        assert!(page.models.is_empty() && page.status.is_none());
        assert!(!page.show_key);
        assert!(page.busy.is_none());
        page.form.config.validate().unwrap();
        if preset == OLLAMA {
            assert!(page.form.key.is_empty() && provider.api_key_ref.is_empty());
            assert_eq!(provider.model, ProviderConfig::default().model);
            assert_eq!(provider.base_url, ProviderConfig::default().base_url);
        } else {
            assert!(provider.base_url.starts_with("https://"));
            assert_eq!(&**page.form.key, "sk-only-in-the-editor");
            assert_eq!(provider.api_key_ref, "env://OLD_REFERENCE");
        }
    }
}

// Run real egui frames, including pointer hit testing, without a window server.
fn frame(page: &mut Settings<'_>, ctx: &egui::Context, size: [f32; 2], scale: f32, events: Vec<Event>) -> egui::FullOutput {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
        events,
        ..Default::default()
    };
    input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
    ctx.run(input, |ctx| page.update(ctx, &mut eframe::Frame::_new_kittest()))
}

fn render(page: &mut Settings<'_>, ctx: &egui::Context, size: [f32; 2], events: Vec<Event>) -> Vec<(String, Rect)> {
    frame(page, ctx, size, 1.0, events).shapes.into_iter().filter_map(|shape| {
        if let Shape::Text(text) = shape.shape {
            Some((text.galley.text().to_owned(), text.galley.rect.translate(text.pos.to_vec2())))
        } else {
            None
        }
    }).collect()
}

fn bounds(labels: &[(String, Rect)], label: &str) -> Rect {
    labels.iter().find(|(text, _)| text == label)
        .unwrap_or_else(|| panic!("missing label {label}")).1
}

fn pointer(pos: egui::Pos2, pressed: bool) -> Vec<Event> {
    vec![Event::PointerMoved(pos), Event::PointerButton {
        pos, button: PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE,
    }]
}

#[tokio::test]
async fn action_buttons_stay_put_during_progress_and_validation_errors() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut saved = None;
    let mut page = settings(&mut saved);
    // Fail locally before any connection or save.
    page.form.provider_mut().base_url.clear();
    let size = [490.0, 420.0];
    let initial = render(&mut page, &ctx, size, vec![]);
    for (label, operation) in [("测试连接", Operation::Test), ("拉取模型列表", Operation::Models),
        ("保存配置", Operation::Save)]
    {
        let target = bounds(&initial, label);
        for pressed in [true, false] {
            render(&mut page, &ctx, size, pointer(target.center(), pressed));
        }
        let progress = render(&mut page, &ctx, size, vec![]);
        assert_eq!(bounds(&progress, label), target);
        let pending = page.busy.as_mut().unwrap();
        assert_eq!(pending.op, operation);
        (&mut pending.task).await.unwrap();
        let error = render(&mut page, &ctx, size, vec![]);
        assert_eq!(bounds(&error, label), target);
        assert_eq!(page.status.as_ref().unwrap().0, ERROR);
        assert!(page.saved.is_none());
    }
}

#[test]
fn output_and_timeout_can_be_typed_as_zero_or_larger_values() {
    for (budget, seconds) in [(0, 0), (65_536, 300)] {
        let ctx = egui::Context::default();
        setup(&ctx);
        let mut saved = None;
        let mut page = settings(&mut saved);
        let size = [620.0, 608.0];
        for (label, new) in [("8192 tokens", budget.to_string()), ("120 秒", seconds.to_string())] {
            let initial = render(&mut page, &ctx, size, vec![]);
            let pos = bounds(&initial, label).center();
            render(&mut page, &ctx, size, pointer(pos, true));
            render(&mut page, &ctx, size, pointer(pos, false));
            render(&mut page, &ctx, size, vec![]);
            render(&mut page, &ctx, size, vec![Event::Text(new)]);
            render(&mut page, &ctx, size, vec![Event::Key {
                key: egui::Key::Enter, physical_key: None, pressed: true,
                repeat: false, modifiers: egui::Modifiers::NONE,
            }]);
        }
        let provider = page.form.config.active_provider().unwrap();
        assert_eq!(provider.max_tokens, budget);
        assert_eq!(provider.timeout_ms, seconds * 1000);
        page.form.config.validate().unwrap();
    }
}

#[test]
fn model_picker_and_privacy_controls_are_clickable() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut saved = None;
    let mut page = settings(&mut saved);
    page.models = vec!["first".into(), "new-model".into()];
    let size = [594.0, 700.0];
    let mut labels = render(&mut page, &ctx, size, vec![]);
    for label in ["选择模型", "new-model", "通用设置", "敏感信息脱敏"] {
        let pos = bounds(&labels, label).center();
        for pressed in [true, false] {
            render(&mut page, &ctx, size, pointer(pos, pressed));
        }
        labels = render(&mut page, &ctx, size, vec![]);
    }
    assert_eq!(page.form.provider_mut().model, "new-model");
    assert!(page.form.config.privacy.pii_masking);
}

#[test]
fn key_toggle_masks_the_editor_and_ollama_clears_it() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut saved = None;
    let mut page = settings(&mut saved);
    page.form.key.push_str("sk-ui-example");
    let mut draw = |events| render(&mut page, &ctx, [594.0, 700.0], events);
    draw(vec![]);
    draw(vec![]);
    let mut labels = draw(vec![]);
    assert!(!labels.iter().any(|(text, _)| text.contains("sk-ui-example")));
    for label in ["显示", "隐藏", "显示", "本机 Ollama"] {
        let pos = bounds(&labels, label).center();
        for pressed in [true, false] {
            draw(pointer(pos, pressed));
        }
        labels = draw(vec![]);
        let visible = labels.iter().any(|(text, _)| text == "sk-ui-example");
        assert_eq!(visible, label == "显示");
    }
    bounds(&labels, "本机 Ollama 免认证时留空");
    assert!(page.form.key.is_empty());
    assert!(!page.show_key);
}

#[test]
fn shortcuts_and_presets_fit_the_minimum_window() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut saved = None;
    let mut page = settings(&mut saved);
    let size = [490.0, 420.0];
    render(&mut page, &ctx, size, vec![]);
    let labels = render(&mut page, &ctx, size, vec![]);
    bounds(&labels, "模型服务");
    let row = bounds(&labels, "DeepSeek");
    for preset in PRESETS {
        let button = bounds(&labels, preset.name);
        assert!((button.center().y - row.center().y).abs() <= 0.5, "{} {button:?} {row:?}", preset.name);
        assert!(button.right() < size[0]);
    }
    assert!(bounds(&labels, "显示").right() < size[0]);
    let note = bounds(&labels, "密钥优先存入系统凭据库，不可用时保存在本机私有文件。");
    let model = bounds(&labels, "模型名称");
    assert!(note.right() < size[0] && note.bottom() < model.top(), "{note:?} {model:?}");
    page.page = Page::General;
    render(&mut page, &ctx, size, vec![]);
    render(&mut page, &ctx, size, vec![
        Event::PointerMoved(egui::pos2(230.0, 150.0)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Page, delta: vec2(0.0, -2.0),
            modifiers: egui::Modifiers::NONE,
        },
    ]);
    for _ in 0..12 { render(&mut page, &ctx, size, vec![]); }
    let scrolled = render(&mut page, &ctx, size, vec![]);
    bounds(&scrolled, "隐私与启动");
    let privacy = bounds(&scrolled, "用逗号或换行分隔进程名。ReTalk 不会读取这些应用的输入或截图。");
    let button = bounds(&labels, "保存配置");
    assert!(button.bottom() < size[1] && privacy.bottom() < button.top());
    assert_eq!(bounds(&scrolled, "保存配置"), button);
    page.form.config.hotkeys.trigger = "Alt+T".into();
    render(&mut page, &ctx, [594.0, 700.0], vec![]);
    let labels = render(&mut page, &ctx, [594.0, 700.0], vec![]);
    assert!(labels.iter().any(|(text, _)| text == "Alt+T"));
    #[cfg(target_os = "linux")]
    bounds(&labels, "登录时自动启动 ReTalk");
}

#[test]
fn fields_align_and_have_a_visible_focus_ring_at_fractional_scale() {
    let ctx = egui::Context::default();
    setup(&ctx);
    let mut saved = None;
    let mut page = settings(&mut saved);
    let size = [620.0, 720.0];
    let mut draw = |events| frame(&mut page, &ctx, size, 1.75, events);
    draw(vec![]);
    let output = draw(vec![]);
    let rectangles: Vec<_> = output.shapes.iter().filter_map(|shape| match &shape.shape {
        Shape::Rect(rect) => Some(rect),
        _ => None,
    }).collect();
    let fields: Vec<_> = rectangles.iter().filter(|r| r.corner_radius.nw == 9
        && r.rect.width() > 300.0 && r.rect.height() == FIELD_HEIGHT).collect();
    assert!(fields.len() >= 3);
    let input = fields[0].rect;
    for field in &fields {
        assert!((field.rect.left() - input.left()).abs() < 0.5);
    }
    assert!((size[0] - input.right() - f32::from(MARGIN)).abs() < 0.5);
    let pos = input.center();
    for pressed in [true, false] {
        draw(pointer(pos, pressed));
    }
    let focused = draw(vec![]);
    assert!(focused.shapes.iter().any(|shape| matches!(&shape.shape, Shape::Rect(r)
        if r.rect == input && r.stroke.color == ACCENT && r.stroke.width > 1.0)));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn invalid_profile_cannot_enable_autostart() {
    let root = tempfile::tempdir().unwrap();
    let mut saved = None;
    let mut page = settings(&mut saved);
    page.autostart = autostart::Autostart::read(root.path());
    page.autostart.as_mut().unwrap().enabled = true;
    page.form.provider_mut().model.clear();
    let ctx = egui::Context::default();
    page.start(&ctx, Operation::Save);
    (&mut page.busy.as_mut().unwrap().task).await.unwrap();
    page.poll(&ctx);
    assert_eq!(page.status.unwrap().0, ERROR);
    assert!(page.saved.is_none());
    assert!(!root.path().join("autostart/retalk.desktop").exists());
}
