#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(windows, path = "settings/windows_startup.rs")]
mod autostart;
mod contacts;
mod styles;
#[cfg(test)]
mod tests;

use super::{
    brand, medium, picker, rgb, role_picker, setup, ACCENT, CANVAS, ERROR, FIELD_HEIGHT, INK, MUTED, PALE,
};
use eframe::egui::{
    self, vec2, Align, Button, Color32, Layout, Margin, RichText, Stroke, TextEdit, Ui,
    ViewportCommand,
};
use retalk_app::preferences::Form;
use retalk_core::{config::AppConfig, llm::{Thinking, ThinkingApi}};
use retalk_platform::PlatformResult;
use std::sync::mpsc;
use tokio::{sync::watch, task::JoinHandle};
use zeroize::Zeroize;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Preset {
    name: &'static str,
    base_url: &'static str,
    model: &'static str,
}

const OLLAMA: Preset = Preset {
    name: "本机 Ollama",
    base_url: "http://127.0.0.1:11434/v1",
    model: "qwen2.5:14b",
};
const PRESETS: [Preset; 5] = [
    Preset {
        name: "DeepSeek",
        base_url: "https://api.deepseek.com/v1",
        model: "deepseek-flash",
    },
    Preset {
        name: "通义千问",
        base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
        model: "qwen-plus",
    },
    Preset {
        name: "硅基流动",
        base_url: "https://api.siliconflow.cn/v1",
        model: "Qwen/Qwen2.5-7B-Instruct",
    },
    Preset {
        name: "OpenAI",
        base_url: "https://api.openai.com/v1",
        model: retalk_core::llm::OPENAI_PRESET_MODEL,
    },
    OLLAMA,
];

const ACTION_HEIGHT: f32 = 36.0;
const DEFAULT_SIZE: [f32; 2] = [660.0, 680.0];
const STATUS_HEIGHT: f32 = 18.0;
const MARGIN: i8 = 26;
const LABEL: Color32 = rgb(0x45585C);

fn single_line(value: &mut String) -> TextEdit<'_> {
    TextEdit::singleline(value)
        .desired_width(f32::INFINITY)
        .min_size(vec2(0.0, FIELD_HEIGHT))
        .margin(Margin::symmetric(10, 5))
        .vertical_align(Align::Center)
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(3.0);
    ui.separator();
    ui.add_space(2.0);
    ui.heading(title);
}

fn field(ui: &mut Ui, label: &str, contents: impl FnOnce(&mut Ui)) {
    const LABEL_WIDTH: f32 = 84.0;
    ui.horizontal_top(|ui| {
        let size = vec2(LABEL_WIDTH, FIELD_HEIGHT);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.set_width(LABEL_WIDTH);
            ui.label(RichText::new(label).size(14.0).color(LABEL));
        });
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.0;
            contents(ui);
        });
    });
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).small().color(MUTED)).wrap());
}

fn toggle(ui: &mut Ui, checked: &mut bool, label: &str) {
    let font = egui::FontId::proportional(14.0);
    let text = ui.painter().layout_no_wrap(label.into(), font, INK);
    let size = vec2(text.size().x + 44.0, 28.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *checked = !*checked;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(
        egui::WidgetType::Checkbox, ui.is_enabled(), *checked, label,
    ));
    let on = ui.ctx().animate_bool(response.id, *checked);
    let track = egui::Rect::from_center_size(rect.left_center() + vec2(17.0, 0.0), vec2(34.0, 20.0));
    let painter = ui.painter();
    painter.rect_filled(track, 10, if *checked { ACCENT } else { rgb(0xB4C2C5) });
    painter.circle_filled(track.left_center() + vec2(10.0 + 14.0 * on, 0.0), 7.5, Color32::WHITE);
    if response.has_focus() {
        painter.rect_stroke(track.expand(2.0), 12, (1.0, ACCENT), egui::StrokeKind::Inside);
    }
    painter.galley(rect.left_center() + vec2(44.0, -text.size().y / 2.0), text, INK);
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    Model,
    Styles,
    Contacts,
    General,
}

pub enum Notice {
    FirstRun,
    Error(String),
}

/// Saving closes the form and hands the validated configuration back to the
/// desktop loop. Closing the window manually leaves the previous file alone.
pub fn show(
    config: AppConfig,
    notice: Option<Notice>,
    requests: &mut watch::Receiver<crate::DesktopRequest>,
) -> PlatformResult<Option<AppConfig>> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../../../assets/icons/retalk.png"))
                .expect("embedded ReTalk icon"))
            .with_inner_size(DEFAULT_SIZE)
            .with_min_inner_size([490.0, 420.0]),
        renderer: eframe::Renderer::Glow,
        centered: true,
        run_and_return: true,
        ..Default::default()
    };
    let mut saved = None;
    let result = &mut saved;
    let mut focus_task = None;
    let task = &mut focus_task;
    let reopen = requests.clone();
    let window = eframe::run_native("ReTalk · 设置", options, Box::new(move |cc| {
        setup(&cc.egui_ctx);
        *task = Some(tokio::spawn(focus_on_relaunch(cc.egui_ctx.clone(), reopen)));
        Ok(Box::new(Settings {
            page: Page::Model,
            form: Form::new(config),
            contacts: contacts::Panel::default(),
            styles: styles::Panel::default(),
            show_key: false,
            #[cfg(any(target_os = "linux", windows))]
            autostart: autostart::Autostart::load(),
            models: Vec::new(),
            status: notice.map(|notice| match notice {
                Notice::FirstRun => (MUTED, "首次使用，请确认模型服务并保存配置".into()),
                Notice::Error(message) => (ERROR, message),
            }),
            busy: None,
            saved: result,
        }))
    }));
    if let Some(task) = focus_task {
        task.abort();
    }
    // Clicks received while editing belong to this window.
    requests.mark_unchanged();
    window.map_err(|err| format!("无法打开设置窗口，{err}"))?;
    Ok(saved)
}

async fn focus_on_relaunch(ctx: egui::Context, mut requests: watch::Receiver<crate::DesktopRequest>) {
    while requests.changed().await.is_ok() {
        if *requests.borrow_and_update() == crate::DesktopRequest::Quit {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation { Test, Models, Probe, Save }

enum Outcome {
    Connected,
    Models(Vec<String>),
    Probed(Option<ThinkingApi>),
    Saved(AppConfig),
    #[cfg(any(target_os = "linux", windows))]
    AutostartFailed(AppConfig, std::io::Error),
}

struct Pending {
    task: JoinHandle<()>,
    result: mpsc::Receiver<PlatformResult<Outcome>>,
    op: Operation,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Settings<'a> {
    page: Page,
    form: Form,
    contacts: contacts::Panel,
    styles: styles::Panel,
    show_key: bool,
    #[cfg(any(target_os = "linux", windows))]
    autostart: std::io::Result<autostart::Autostart>,
    models: Vec<String>,
    status: Option<(Color32, String)>,
    busy: Option<Pending>,
    saved: &'a mut Option<AppConfig>,
}

impl Settings<'_> {
    fn connection_changed(&mut self) {
        self.models.clear();
        self.form.provider_mut().thinking = None;
        self.status = None;
    }

    // Never carry a saved key or gateway header to a different server,
    // including a change of scheme or port. Editing only a path is safe.
    fn clear_credentials_if_needed(&mut self, ctx: &egui::Context, previous: &str, local_preset: bool) {
        use retalk_core::llm::normalize_base_url;
        let provider = self.form.provider_mut();
        let same_origin = normalize_base_url(previous).is_ok_and(|old|
            normalize_base_url(&provider.base_url).is_ok_and(|new| new.origin() == old.origin()));
        if local_preset || !same_origin {
            provider.api_key_ref.clear();
            provider.custom_headers.clear();
            self.form.key.zeroize();
            self.show_key = false;
            // Undo must not restore the previous service's credentials.
            TextEdit::store_state(ctx, egui::Id::new("api-key"), Default::default());
        }
    }

    fn apply_preset(&mut self, ctx: &egui::Context, preset: Preset) {
        let provider = self.form.provider_mut();
        let previous = std::mem::replace(&mut provider.base_url, preset.base_url.into());
        provider.name = preset.name.into();
        provider.model = preset.model.into();
        self.clear_credentials_if_needed(ctx, &previous, preset == OLLAMA);
        self.show_key = false;
        self.connection_changed();
    }

    fn start(&mut self, ctx: &egui::Context, op: Operation) {
        if self.busy.is_some() { return; }
        if op == Operation::Save {
            if let Err(message) = self.styles.finish(&mut self.form.config) {
                self.page = Page::Styles;
                self.status = Some((ERROR, message.into()));
                return;
            }
        }
        self.status = None;
        self.show_key = false;
        let (tx, result) = mpsc::channel();
        let form = self.form.clone();
        #[cfg(any(target_os = "linux", windows))]
        let autostart = self.autostart.as_ref().ok().cloned();
        let ctx = ctx.clone();
        let task = tokio::spawn(async move {
            let response: PlatformResult<Outcome> = async {
                Ok(match op {
                    Operation::Test => {
                        form.client().await?.test_connection().await?;
                        Outcome::Connected
                    }
                    Operation::Models => Outcome::Models(form.client().await?.list_models().await?),
                    Operation::Probe => {
                        let client = form.client().await?;
                        let api = tokio::time::timeout(std::time::Duration::from_secs(90), client.probe_thinking())
                            .await.map_err(|_| "检测超时，请检查模型服务后重试")??;
                        Outcome::Probed(api)
                    }
                    Operation::Save => {
                        let config = form.save().await?;
                        #[cfg(any(target_os = "linux", windows))]
                        if let Some(startup) = autostart {
                            if let Err(error) = startup.save() {
                                return Ok(Outcome::AutostartFailed(config, error));
                            }
                        }
                        Outcome::Saved(config)
                    }
                })
            }.await;
            let _ = tx.send(response);
            ctx.request_repaint();
        });
        self.busy = Some(Pending { task, result, op });
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.busy else { return };
        let result = match pending.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("操作中断，请重试".into()),
        };
        if pending.op == Operation::Probe && result.is_err() {
            self.form.provider_mut().thinking = None;
        }
        self.busy = None;
        self.status = match result {
            Ok(Outcome::Probed(api)) => {
                let choice = &mut self.form.provider_mut().thinking;
                let enabled = choice.is_some_and(|verified| verified.enabled);
                *choice = api.map(|api| Thinking { api, enabled });
                if api.is_some() {
                    Some((ACCENT, "检测通过，可以设置深度思考。保存配置后生效。".into()))
                } else {
                    Some((MUTED, "未验证到可用的思考开关，将使用默认设置。".into()))
                }
            }
            Ok(Outcome::Connected) => Some((ACCENT, "连接成功".into())),
            Ok(Outcome::Models(models)) => {
                self.models = models;
                if self.models.is_empty() {
                    Some((MUTED, "服务未返回模型，请手动填写".into()))
                } else {
                    Some((ACCENT, format!("已获取 {} 个模型，请在模型名称右侧选择", self.models.len())))
                }
            }
            Ok(Outcome::Saved(config)) => {
                *self.saved = Some(config);
                ctx.send_viewport_cmd(ViewportCommand::Close);
                None
            }
            #[cfg(any(target_os = "linux", windows))]
            Ok(Outcome::AutostartFailed(config, error)) => {
                *self.saved = Some(config);
                Some((ERROR, format!("配置已保存，登录自启更新失败，请重试（{error}）")))
            }
            Err(error) => Some((ERROR, error.to_string())),
        };
    }

    fn navigation(&mut self, ui: &mut Ui) {
        let narrow = ui.available_width() < 484.0;
        let tab_width = if narrow { 80.0 } else { 86.0 };
        egui::containers::Sides::new().height(40.0).show(ui, |ui| {
            brand(ui, 34.0);
            if !narrow {
                ui.label(RichText::new("ReTalk").font(medium(22.0)).color(INK));
            }
        }, |ui| {
            egui::Frame::new().fill(CANVAS).inner_margin(4).corner_radius(12).show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().interact_size.y = 32.0;
                for (page, title) in [
                    (Page::General, "通用设置"), (Page::Contacts, "联系人"),
                    (Page::Styles, "回复偏好"), (Page::Model, "模型服务"),
                ] {
                    let active = self.page == page;
                    let color = if active { ACCENT } else { MUTED };
                    let fill = if active { Color32::WHITE } else { Color32::TRANSPARENT };
                    let label = RichText::new(title).font(medium(14.0)).color(color);
                    let button = Button::new(label).fill(fill).stroke(Stroke::NONE).corner_radius(9);
                    if ui.add_sized([tab_width, 32.0], button).clicked() {
                        if self.page != page && self.status.as_ref().is_some_and(|s| s.0 == ACCENT) {
                            self.status = None;
                        }
                        self.page = page;
                        self.show_key = false;
                    }
                }
            });
        });
    }

    fn presets(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.spacing_mut().button_padding = vec2(2.0, 4.0);
            let count = PRESETS.len() as f32;
            let width = (ui.available_width() - (count - 1.0) * ui.spacing().item_spacing.x) / count;
            for preset in PRESETS {
                let active = self.form.provider_mut().base_url.trim_end_matches('/') == preset.base_url;
                let color = if active { ACCENT } else { LABEL };
                let button = Button::new(RichText::new(preset.name).font(medium(13.0)).color(color)).min_size(vec2(width, 34.0))
                    .fill(if active { PALE } else { CANVAS }).stroke(Stroke::NONE).corner_radius(9);
                if ui.add(button).clicked() {
                    self.apply_preset(ui.ctx(), preset);
                }
            }
        });
    }

    fn provider_fields(&mut self, ui: &mut Ui) {
        ui.scope(|ui| self.presets(ui));
        let mut changed = false;
        field(ui, "服务名称", |ui| {
            ui.add(single_line(&mut self.form.provider_mut().name));
        });
        field(ui, "服务地址", |ui| {
            let previous = self.form.provider_mut().base_url.clone();
            if ui.add(single_line(&mut self.form.provider_mut().base_url)
                .hint_text(RichText::new("https://api.example.com/v1").color(MUTED))).changed() {
                self.clear_credentials_if_needed(ui.ctx(), &previous, false);
                changed = true;
            }
        });
        field(ui, "API Key", |ui| {
            let local = self.form.provider_mut().base_url.trim_end_matches('/') == OLLAMA.base_url;
            ui.horizontal(|ui| {
                let hint = if local { "本机 Ollama 免认证时留空" } else { "密钥、env://变量 或 keyring://retalk/账户" };
                let key_width = ui.available_width() - 54.0 - ui.spacing().item_spacing.x;
                let key = single_line(&mut self.form.key)
                    .id(egui::Id::new("api-key"))
                    .password(!self.show_key)
                    .hint_text(RichText::new(hint).small().color(MUTED));
                changed |= ui.add_sized([key_width, FIELD_HEIGHT], key).changed();
                let label = if self.show_key { "隐藏" } else { "显示" };
                if ui.add_sized([54.0, FIELD_HEIGHT], Button::new(label)).clicked() {
                    self.show_key = !self.show_key;
                }
            });
            note(ui, "优先使用系统凭据库，不可用时将密钥明文保存在本机私有文件。");
        });
        if changed {
            self.connection_changed();
        }

        let p = self.form.provider_mut();
        let old_model = p.model.clone();
        field(ui, "模型名称", |ui| {
            ui.horizontal(|ui| {
                let width = ui.available_width();
                let select_width = 104.0;
                let input_width = if self.models.is_empty() {
                    width
                } else {
                    width - select_width - ui.spacing().item_spacing.x
                };
                ui.add_sized([input_width, FIELD_HEIGHT],
                    single_line(&mut p.model).hint_text("输入模型名称"));
                if !self.models.is_empty() {
                    picker(ui, "models", "选择模型", select_width, |ui| {
                        ui.set_max_width(width);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        for model in &self.models {
                            if ui.selectable_label(p.model == *model, model).clicked() {
                                p.model.clone_from(model);
                            }
                        }
                    });
                }
            });
        });
        if p.model != old_model {
            p.thinking = None;
            self.status = None;
        }
        section(ui, "生成偏好");
        field(ui, "输出上限", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_sized([110.0, FIELD_HEIGHT], egui::DragValue::new(&mut p.max_tokens).speed(64).suffix(" tokens"));
                ui.add_space(12.0);
                ui.label(RichText::new("请求超时").size(14.0).color(LABEL));
                let mut seconds = p.timeout_ms as f64 / 1000.0;
                if ui.add_sized([90.0, FIELD_HEIGHT], egui::DragValue::new(&mut seconds)
                    .range(0.0..=f64::INFINITY).suffix(" 秒")).changed()
                {
                    p.timeout_ms = (seconds * 1000.0).round() as u64;
                }
            });
            note(ui, "上限填 0 由模型决定，超时填 0 可一直等待。");
        });
        field(ui, "生成温度", |ui| {
            egui::containers::Sides::new().height(FIELD_HEIGHT).shrink_left().show(ui, |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 74.0).max(72.0);
                ui.spacing_mut().slider_rail_height = 4.0;
                ui.spacing_mut().interact_size.y = 18.0;
                ui.spacing_mut().button_padding.y = 2.0;
                let visuals = ui.visuals_mut();
                visuals.widgets.inactive.bg_fill = super::BORDER;
                let w = &mut visuals.widgets;
                for state in [&mut w.inactive, &mut w.hovered, &mut w.active] {
                    state.fg_stroke = Stroke::new(2.0_f32, ACCENT);
                }
                visuals.selection.bg_fill = ACCENT;
                ui.add(egui::Slider::new(&mut p.temperature, 0.0..=2.0)
                    .step_by(0.05).fixed_decimals(2).trailing_fill(true)
                    .handle_shape(egui::style::HandleShape::Circle));
            }, |ui| toggle(ui, &mut p.stream, "流式输出"));
        });
        field(ui, "输入上限", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_sized([110.0, FIELD_HEIGHT], egui::DragValue::new(&mut self.form.config.input_chars)
                    .range(0..=u32::MAX as usize).speed(100).suffix(" 字"));
                note(ui, "草稿和可见对话合计，0 表示不限。");
            });
        });
        let mut probe = false;
        field(ui, "深度思考", |ui| {
            let choice = &mut self.form.provider_mut().thinking;
            ui.horizontal(|ui| {
                let mut disabled = false;
                let verified = choice.is_some();
                let enabled = choice.as_mut().map_or(&mut disabled, |choice| &mut choice.enabled);
                ui.add_enabled_ui(verified, |ui| {
                    toggle(ui, enabled, if verified { "启用" } else { "未验证" });
                });
                probe = ui.button(if verified { "重新检测" } else { "检测支持" }).clicked();
            });
            note(ui, "检测只发送固定算术题，最多请求 6 次，可能消耗少量额度。");
        });
        if probe {
            self.start(ui.ctx(), Operation::Probe);
        }
    }

    fn general_fields(&mut self, ui: &mut Ui) {
        ui.heading("输入与预览");
        field(ui, "触发快捷键", |ui| {
            ui.add(single_line(&mut self.form.config.hotkeys.trigger).hint_text("Alt+R"));
            note(ui, "在聊天输入框触发，空框预测回复，有文字时润色草稿。");
        });
        let identities: Vec<_> = self.form.config.identities.iter()
            .map(|item| (item.id.clone(), item.name.clone())).collect();
        field(ui, "默认角色", |ui| {
            ui.horizontal(|ui| {
                role_picker(ui, &mut self.form.config.default_role, &identities);
                note(ui, "可在预览时为每位联系人单独选择。");
            });
        });
        field(ui, "预览操作", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 22.0;
                for (key, label) in [("Tab", "接受"), ("Esc", "取消"), ("Ctrl+R", "换一版")] {
                    egui::Frame::new().corner_radius(6).fill(CANVAS)
                        .inner_margin(Margin::symmetric(7, 3))
                        .show(ui, |ui| { ui.label(RichText::new(key).size(13.0).color(LABEL)); });
                    ui.label(RichText::new(label).size(14.0).color(MUTED));
                    ui.add_space(7.0);
                }
            });
        });
        section(ui, "隐私与启动");
        field(ui, "偏好设置", |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                toggle(ui, &mut self.form.config.privacy.pii_masking, "敏感信息脱敏");
                #[cfg(any(target_os = "linux", windows))]
                match &mut self.autostart {
                    Ok(startup) => toggle(ui, &mut startup.enabled, "登录时自动启动 ReTalk"),
                    Err(error) => { ui.colored_label(ERROR, format!("无法读取登录自启设置（{error}）")); }
                }
            });
        });
        field(ui, "排除应用", |ui| {
            ui.add(TextEdit::multiline(&mut self.form.blocked)
                .desired_width(f32::INFINITY).desired_rows(2)
                .margin(Margin::symmetric(10, 8))
                .hint_text("输入进程名"));
            note(ui, "用逗号或换行分隔进程名。ReTalk 不会读取这些应用的输入或截图。");
        });
    }

    fn status_line(&self, ui: &mut Ui) {
        ui.spacing_mut().interact_size.y = STATUS_HEIGHT;
        ui.horizontal(|ui| {
            ui.set_height(STATUS_HEIGHT);
            if let Some(pending) = &self.busy {
                ui.add(egui::Spinner::new().size(14.0).color(ACCENT));
                ui.colored_label(MUTED, match pending.op {
                    Operation::Test => "正在测试连接…",
                    Operation::Models => "正在拉取模型…",
                    Operation::Probe => "正在对比开启和关闭思考时的响应…",
                    Operation::Save => "正在保存…",
                });
            } else if let Some((color, message)) = &self.status {
                ui.add(egui::Label::new(RichText::new(message).size(13.5).color(*color)).truncate())
                    .on_hover_text(message);
            }
        });
    }

    fn actions(&mut self, ui: &mut Ui) {
        let mut op = None;
        ui.add_enabled_ui(self.busy.is_none(), |ui| {
            ui.spacing_mut().interact_size.y = ACTION_HEIGHT;
            ui.horizontal(|ui| {
                if self.page == Page::Model {
                    if ui.add_sized([94.0, ACTION_HEIGHT], Button::new("测试连接")).clicked() {
                        op = Some(Operation::Test);
                    }
                    if ui.add_sized([120.0, ACTION_HEIGHT], Button::new("拉取模型列表")).clicked() {
                        op = Some(Operation::Models);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let save = Button::new(RichText::new("保存配置").font(medium(14.0)).color(Color32::WHITE))
                        .fill(ACCENT).stroke(Stroke::NONE).corner_radius(9);
                    if ui.add_sized([112.0, ACTION_HEIGHT], save).clicked() {
                        op = Some(Operation::Save);
                    }
                });
            });
        });
        if let Some(op) = op {
            self.start(ui.ctx(), op);
        }
    }
}

impl eframe::App for Settings<'_> {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if !ctx.input(|i| i.focused) {
            self.show_key = false;
        }
        if matches!(self.busy.as_ref().map(|p| p.op), Some(Operation::Save))
            && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        }
        let actions = egui::Frame::new().fill(Color32::WHITE)
            .inner_margin(Margin::symmetric(MARGIN, 12));
        // Size the panel before painting, including the very first frame of
        // a progress or error message. Buttons stay pinned to the bottom.
        let feedback = self.busy.is_some() || self.status.is_some();
        let mut height = ACTION_HEIGHT + actions.inner_margin.sum().y;
        if feedback {
            height += STATUS_HEIGHT + ctx.style().spacing.item_spacing.y;
        }
        egui::TopBottomPanel::bottom("actions").exact_height(height).frame(actions).show(ctx, |ui| {
            if feedback { self.status_line(ui); }
            self.actions(ui);
        });
        egui::TopBottomPanel::top("navigation").show_separator_line(false).frame(
            egui::Frame::new().fill(Color32::WHITE).inner_margin(Margin::symmetric(MARGIN, 12))
        ).show(ctx, |ui| self.navigation(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(Color32::WHITE)).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt(self.page).auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin::symmetric(MARGIN, 6)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = match self.page {
                        Page::Model | Page::Contacts => 8.0,
                        _ => 12.0,
                    };
                    ui.add_enabled_ui(self.busy.is_none(), |ui| match self.page {
                        Page::Model => self.provider_fields(ui),
                        Page::Styles => self.styles.show(ui, &mut self.form.config),
                        Page::Contacts => self.contacts.show(ui, &mut self.form.config.profiles),
                        Page::General => self.general_fields(ui),
                    });
                });
            });
        });
    }
}
