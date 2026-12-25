//! Per-account preferences stored in the local SQLite database.
use super::{egui, field, note, section, single_line, toggle, TextEdit, Ui, ERROR};
use retalk_core::{
    config::RoleMemory,
    profiles::{ContactBook, Manage, Mode, Profile, ProfileSettings},
};

#[derive(Default)]
pub(super) struct Panel {
    account: String,
    search: String,
    rows: Vec<Profile>,
    confirm: Option<(i64, bool)>,
    status: String,
}

fn display_app(app: &str) -> &str {
    match app {
        "wechat" => "微信",
        "wecom" => "企业微信",
        "qq" => "QQ",
        "tim" => "TIM",
        "feishu" => "飞书",
        "lark" => "Lark",
        "dingtalk" => "钉钉",
        other => other,
    }
}

fn matches(name: &str, app: &str, query: &str) -> bool {
    let lower = query.trim().to_lowercase();
    [name, app, display_app(app)].iter().any(|s| s.to_lowercase().contains(&lower))
}

impl Panel {
    pub(super) fn show(&mut self, ui: &mut Ui, settings: &mut ProfileSettings) {
        ui.heading("联系人画像");
        toggle(ui, &mut settings.enabled, "在本机学习私聊风格");
        note(ui, "触发时在本机记录备注、偏好和表达统计。生成时会将相关偏好与风格摘要发给模型。");
        let mut editing = false;
        field(ui, "账号分组", |ui| {
            editing = ui.add(single_line(&mut settings.account).char_limit(40)).has_focus();
            note(ui, "切换聊天账号请更换分组，同名联系人请设置不同备注。");
        });
        section(ui, "本组联系人");
        let account = settings.account.trim().to_owned();
        let mut request = None;
        if self.account != account {
            if editing || !settings.valid_account() {
                note(ui, "输入分组名称后按回车查看联系人。");
                return;
            }
            *self = Self { account: account.clone(), ..Self::default() };
            request = Some(Manage::List { account: account.clone() });
        }
        ui.horizontal(|ui| {
            let width = ui.available_width() - 80.0;
            let search = single_line(&mut self.search)
                .desired_width(width)
                .hint_text(egui::RichText::new("按备注或应用搜索").color(super::MUTED));
            if ui.add(search).changed() {
                self.confirm = None;
            }
            if ui.button("刷新").clicked() {
                request = Some(Manage::List { account: account.clone() });
            }
        });
        if !self.status.is_empty() {
            note(ui, &self.status);
        }
        let mut found = false;
        for row in &mut self.rows {
            if !matches(&row.name, &row.app, &self.search) {
                continue;
            }
            found = true;
            let id = row.id;
            egui::CollapsingHeader::new(format!("{} · {}", row.name, display_app(&row.app)))
                .id_salt(id)
                .show(ui, |ui| {
                    for (title, count, summary) in
                        [("我", row.counts[0], row.me.as_str()), ("对方", row.counts[1], row.peer.as_str())]
                    {
                        let text = if summary.is_empty() { "等待更多不同的消息" } else { summary };
                        note(ui, &format!("{title} · {count} 条 · {text}"));
                    }
                    let prefs = &mut row.preferences;
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut prefs.mode, Mode::Learn, "自动学习");
                        ui.selectable_value(&mut prefs.mode, Mode::Manual, "只用手写偏好");
                        ui.selectable_value(&mut prefs.mode, Mode::Off, "停用此人画像");
                    });
                    ui.add(
                        TextEdit::multiline(&mut prefs.text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(2)
                            .char_limit(2000)
                            .hint_text(
                                egui::RichText::new("例如，先称呼张工，简短说明进度").color(super::MUTED),
                            )
                            .margin(egui::Margin::symmetric(10, 8)),
                    );
                    // Swap the action row in place so the confirmation remains
                    // visible above the fixed footer, including at increased DPI.
                    if let Some((_, delete)) = self.confirm.filter(|(target, _)| *target == id) {
                        let question = if delete {
                            "删除全部偏好和学习结果？下次触发将重新学习。"
                        } else {
                            "清除学习结果并保留已保存的偏好？"
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(ERROR, question);
                            if ui.button("取消").clicked() {
                                self.confirm = None;
                            }
                            if ui.button(if delete { "确认删除" } else { "确认清除" }).clicked() {
                                request = Some(if delete {
                                    Manage::Delete { account: account.clone(), id }
                                } else {
                                    Manage::Reset { account: account.clone(), id }
                                });
                            }
                        });
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("保存此人画像").clicked() {
                                request = Some(Manage::Update {
                                    account: account.clone(),
                                    id,
                                    preferences: prefs.clone(),
                                });
                            }
                            if ui.button("清除学习结果").clicked() {
                                self.confirm = Some((id, false));
                            }
                            if ui.button("删除画像").clicked() {
                                self.confirm = Some((id, true));
                            }
                        });
                    }
                });
        }
        if !found && !self.rows.is_empty() {
            note(ui, "没有匹配的联系人。");
        }
        if let Some(action) = request {
            self.confirm = None;
            let Ok(path) = RoleMemory::path() else {
                self.status = "无法定位设置目录".into();
                return;
            };
            let changed = match &action {
                Manage::List { .. } => None,
                Manage::Update { id, .. } | Manage::Delete { id, .. } | Manage::Reset { id, .. } => Some(*id),
            };
            match ContactBook::beside(&path).manage(action) {
                Ok(mut rows) => {
                    // A per-contact save must not discard pending edits to other contacts.
                    if let Some(id) = changed {
                        let edits: std::collections::HashMap<_, _> = self
                            .rows
                            .drain(..)
                            .filter(|r| r.id != id)
                            .map(|r| (r.id, r.preferences))
                            .collect();
                        for row in &mut rows {
                            if let Some(prefs) = edits.get(&row.id) {
                                row.preferences = prefs.clone();
                            }
                        }
                    }
                    self.rows = rows;
                    self.status = if self.rows.is_empty() {
                        "启用学习并保存后，在私聊窗口按触发快捷键即可添加联系人。"
                    } else if changed.is_some() {
                        "已更新本机画像，下次生成时生效。"
                    } else {
                        "每位联系人的偏好需单独保存。"
                    }
                    .into();
                }
                Err(e) => self.status = e.to_string(),
            }
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
impl Panel {
    // Seed the list without opening the user's real database.
    pub(super) fn with_profile(profile: Profile) -> Self {
        Self {
            account: profile.account.clone(),
            rows: vec![profile],
            status: "每位联系人的偏好需单独保存。".into(),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_by_remark_or_application() {
        for query in ["小陈", "微信", "WECHAT", " chen ", ""] {
            assert!(super::matches("小陈 Chen", "wechat", query));
        }
        assert!(!super::matches("小陈 Chen", "wechat", "企业微信"));
    }
}
