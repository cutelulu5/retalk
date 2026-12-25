//! Edit a reusable identity separately from the default role. The role map
//! refers to a stable ID, so renaming does not reassign any contacts.
use super::{egui, field, note, picker, section, single_line, AppConfig, TextEdit, Ui, ERROR};
use retalk_app::coordinator::ROLES;
use retalk_core::{
    config::{Identity, ReplyStyles},
    RelationshipRole,
};

#[derive(Default)]
pub(super) struct Panel {
    scope: String,
    draft: Option<Identity>,
    confirm_delete: bool,
    warning: Option<&'static str>,
}

fn preference<'a>(text: &'a mut String, rows: usize, hint: &str) -> TextEdit<'a> {
    TextEdit::multiline(text)
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .margin(egui::Margin::symmetric(10, 8))
        .char_limit(2000)
        .hint_text(egui::RichText::new(hint).color(super::MUTED))
}

impl Panel {
    fn edit(&mut self, existing: Option<&Identity>) {
        self.draft = Some(existing.cloned().unwrap_or_else(|| Identity {
            id: String::new(),
            name: String::new(),
            style: String::new(),
        }));
        self.warning = None;
        self.confirm_delete = false;
    }

    pub(super) fn finish(&mut self, config: &mut AppConfig) -> Result<(), &'static str> {
        let Some(draft) = self.draft.as_ref() else { return Ok(()) };
        let name = draft.name.trim();
        let style = draft.style.trim();
        if name.is_empty() || name.chars().count() > 24 || style.is_empty() || style.chars().count() > 2000 {
            return Err("请填写身份名称和回复风格，名称最多 24 字，风格最多 2000 字。");
        }
        if matches!(name, "自动" | "甲方" | "乙方" | "领导" | "同事" | "自定义" | "关系未识别" | "通用偏好")
            || config.identities.iter().any(|item| item.id != draft.id && item.name.trim() == name)
        {
            return Err("这个身份名称已使用，请换一个名称。");
        }
        let mut item = Identity { name: name.into(), style: style.into(), id: draft.id.clone() };
        if item.id.is_empty() {
            let mut bytes = [0; 16];
            getrandom::fill(&mut bytes).map_err(|_| "无法创建身份标识，请重试。")?;
            item.id = format!("{:032x}", u128::from_be_bytes(bytes));
            config.default_role = RelationshipRole::Named(item.id.clone());
            config.identities.push(item.clone());
        } else {
            let old =
                config.identities.iter_mut().find(|i| i.id == item.id).ok_or("此身份已删除，请重新选择。")?;
            *old = item.clone();
        }
        self.scope = format!("Named:{}", item.id);
        self.draft = None;
        self.warning = None;
        self.confirm_delete = false;
        Ok(())
    }

    fn delete(&mut self, config: &mut AppConfig) {
        let Some(draft) = self.draft.take() else { return };
        let role = RelationshipRole::Named(draft.id.clone());
        config.identities.retain(|item| item.id != draft.id);
        config.styles.roles.remove(&ReplyStyles::key(&role));
        if config.default_role == role {
            config.default_role = RelationshipRole::Auto;
        }
        self.scope.clear();
        self.confirm_delete = false;
        self.warning = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, config: &mut AppConfig) {
        if self.draft.is_some() {
            self.editor(ui, config);
            return;
        }
        ui.heading("表达习惯");
        let mut choices = vec![(String::new(), "通用偏好".to_owned())];
        choices.extend(ROLES.iter().map(|role| {
            let label = if *role == RelationshipRole::Auto {
                "关系未识别"
            } else {
                super::super::role_name(role)
            };
            (ReplyStyles::key(role), label.to_owned())
        }));
        choices.extend(config.identities.iter().map(|i| (format!("Named:{}", i.id), i.name.clone())));
        let label = choices.iter().find(|(key, _)| key == &self.scope).unwrap_or(&choices[0]);
        field(ui, "编辑范围", |ui| {
            picker(ui, "style-scope", &label.1, ui.available_width(), |ui| {
                for (key, name) in &choices {
                    ui.selectable_value(&mut self.scope, key.clone(), name);
                }
            });
        });
        ui.push_id(&self.scope, |ui| {
            field(ui, "回复偏好", |ui| {
                if self.scope.is_empty() {
                    ui.add(preference(&mut config.styles.general, 4, "简短自然，不用客套话"));
                } else {
                    let entry = config.styles.roles.entry(self.scope.clone()).or_default();
                    ui.add(preference(&mut entry.text, 4, "先说结论，再说明下一步"));
                    if entry.text.is_empty() {
                        config.styles.roles.remove(&self.scope);
                    }
                }
                note(ui, "身份偏好优先于通用偏好。切换编辑范围不会更改默认身份。");
            });
        });
        section(ui, "自定义身份");
        if ui.button("新建身份").clicked() {
            self.edit(None);
        }
        for item in &config.identities {
            ui.push_id(&item.id, |ui| {
                egui::containers::Sides::new().shrink_left().show(
                    ui,
                    |ui| {
                        ui.add(egui::Label::new(&item.name).truncate());
                    },
                    |ui| {
                        if ui.button("编辑").clicked() {
                            self.edit(Some(item));
                        }
                        if config.default_role == RelationshipRole::Named(item.id.clone()) {
                            ui.colored_label(super::ACCENT, "默认身份");
                        } else if ui.button("设为默认").clicked() {
                            config.default_role = RelationshipRole::Named(item.id.clone());
                        }
                    },
                );
            });
        }
    }

    fn editor(&mut self, ui: &mut Ui, config: &mut AppConfig) {
        let Some(draft) = &mut self.draft else { return };
        let creating = draft.id.is_empty();
        ui.heading(if creating { "新建身份" } else { "编辑身份" });
        ui.push_id(("identity", &draft.id), |ui| {
            field(ui, "身份名称", |ui| {
                ui.add(
                    single_line(&mut draft.name)
                        .char_limit(24)
                        .hint_text(egui::RichText::new("例如，项目负责人").color(super::MUTED)),
                );
            });
            field(ui, "回复风格", |ui| {
                ui.add(preference(&mut draft.style, 5, "先说结论，再列下一步。语气友好，尽量用短句。"));
                note(
                    ui,
                    if creating {
                        "新身份将设为默认。保存配置后生效。"
                    } else {
                        "保存后，已关联的联系人也会使用新名称和风格。"
                    },
                );
            });
        });
        if let Some(warning) = self.warning {
            ui.colored_label(ERROR, warning);
        }
        if self.confirm_delete {
            ui.colored_label(ERROR, "删除身份及其回复偏好？关联的联系人将改用默认身份。");
            ui.horizontal(|ui| {
                if ui.button("取消").clicked() {
                    self.confirm_delete = false;
                }
                if ui.button("确认删除").clicked() {
                    self.delete(config);
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("完成").clicked() {
                self.warning = self.finish(config).err();
            }
            if ui.button("取消").clicked() {
                self.draft = None;
                self.warning = None;
            }
            if !creating && ui.button("删除身份").clicked() {
                self.confirm_delete = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_identity_rename_delete_and_recreate_never_rebinds_old_contacts() {
        let mut cfg = AppConfig::default();
        let mut panel = Panel::default();
        panel.edit(None);
        assert!(panel.finish(&mut cfg).is_err());
        let draft = panel.draft.as_mut().unwrap();
        draft.name = "领导".into();
        draft.style = " 简短 ".into();
        assert!(panel.finish(&mut cfg).is_err());
        panel.draft.as_mut().unwrap().name = " 项目负责人 ".into();
        panel.finish(&mut cfg).unwrap();
        let old = cfg.default_role.clone();
        let first = cfg.identities[0].clone();
        assert_eq!(first.style, "简短");
        cfg.styles.roles.entry(panel.scope.clone()).or_default().text = "以结论开头".into();
        panel.edit(Some(&first));
        panel.draft.as_mut().unwrap().name = "项目导师".into();
        panel.finish(&mut cfg).unwrap();
        assert!(cfg.has_role(&old));
        assert_eq!(cfg.identities[0].id, first.id);
        panel.edit(None);
        let draft = panel.draft.as_mut().unwrap();
        draft.name = "项目导师".into();
        draft.style = "行文简短".into();
        assert!(panel.finish(&mut cfg).is_err());
        panel.edit(Some(&cfg.identities[0]));
        panel.delete(&mut cfg);
        assert!(cfg.identities.is_empty() && cfg.styles.roles.is_empty());
        assert_eq!(cfg.default_role, RelationshipRole::Auto);
        panel.edit(None);
        panel.draft.as_mut().unwrap().name = first.name;
        panel.draft.as_mut().unwrap().style = first.style;
        panel.finish(&mut cfg).unwrap();
        assert!(!cfg.has_role(&old));
        cfg.validate().unwrap();
    }
}
