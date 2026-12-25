//! One reply per job. Only a fresh capture contributes observations. A
//! regenerated reply reads the latest preferences without learning again.
use super::{Action, Driver, Phase, Session};
use retalk_core::{
    llm::CancellationToken,
    privacy::PiiMasker,
    profiles::{ContactBook, Mode, Profile, ProfileError, ProfileSkip},
    prompt::configured_prompt,
    ConversationKind, ReplyMode,
};
use retalk_platform::PlatformResult;

impl Session {
    fn check_length(&self, limit: usize) -> PlatformResult<()> {
        if limit > 0 {
            let draft = match &self.mode {
                ReplyMode::PolishDraft { raw_draft } => raw_draft.chars().count(),
                ReplyMode::DirectReply { .. } => 0,
            };
            let history: usize = self.chat.messages.iter().map(|m| m.text.chars().count()).sum();
            if draft + history > limit {
                return Err(format!("草稿和对话超过 {limit} 字，请缩短内容或调高输入上限").into());
            }
        }
        Ok(())
    }

    fn observe(
        &mut self,
        book: &ContactBook,
    ) -> Result<Option<Profile>, ProfileError> {
        let Ok(key) = &self.contact else {
            return Ok(None);
        };
        let fresh = !std::mem::replace(&mut self.observed, true);
        book.visit(key, fresh.then_some(self.chat.messages.as_slice()))
    }

    fn skipped_profile_status(&self) -> &'static str {
        match self.contact.as_ref().err() {
            Some(ProfileSkip::Disabled) => "",
            Some(ProfileSkip::Unsupported) => "此窗口不支持画像",
            Some(ProfileSkip::NotPrivate) => "疑似非私聊，已跳过画像",
            Some(ProfileSkip::UnclearHeader) => "姓名不明确，已跳过画像",
            Some(ProfileSkip::NoMessages) => "无可见消息，已跳过画像",
            Some(ProfileSkip::OcrUnavailable) => "识别失败，已跳过画像",
            // The contact may have been deleted since the first generation.
            None => "未找到联系人画像",
        }
    }
}

impl Driver {
    pub(super) fn generate(&mut self) -> PlatformResult<()> {
        let Some(session) = &mut self.session else { return Ok(()) };
        self.cancel.cancel();
        self.cancel = CancellationToken::new();
        let cancel = self.cancel.clone();
        session.check_length(self.config.input_chars)?;
        let provider = self.config.active_provider()?.clone();
        let book = ContactBook::beside(&self.roles_path);
        let (profile, profile_status) = match session.observe(&book) {
            Ok(Some(item)) => (Some(item), "已匹配联系人画像"),
            Ok(None) => (None, session.skipped_profile_status()),
            Err(_) => (None, "画像暂不可用，沿用身份偏好"),
        };
        session.profile_id = profile.as_ref().map(|p| p.id);
        let ui = self.ui.clone();
        ui.send_modify(|view| {
            view.phase = Phase::Streaming;
            view.can_retry = false;
            view.text.clear();
            view.profile_active = profile.as_ref().is_some_and(|item| item.preferences.mode != Mode::Off);
            view.profile_status = profile_status.into();
        });
        let mut masker = self.config.privacy.pii_masking.then(PiiMasker::new);
        let kind = session.chat.kind;
        let mut prompt =
            configured_prompt(&self.config, &session.chat, &ui.borrow().role, &session.mode, masker.as_mut());
        self.job = Box::pin(async move {
            if let Some(row) = profile {
                let style = row.personalization();
                let status = match style.preferences.mode {
                    Mode::Off => "此人画像已停用",
                    Mode::Manual => "仅用手动偏好",
                    Mode::Learn if !style.is_active() => "画像学习中",
                    Mode::Learn => "联系人画像 · 本机",
                };
                ui.send_modify(|view| view.profile_status = status.into());
                prompt.apply_contact_style(kind, &style, masker.as_mut());
            }
            let client = retalk_core::llm::OpenAiClient::new(&provider).await?;
            let text = client
                .stream_chat_completion(&prompt, &cancel, |delta| {
                    ui.send_modify(|view| view.text.push_str(delta));
                })
                .await?;
            // Placeholders can span several SSE frames. Only restore a
            // complete, successfully filtered reply.
            let mut reply = match masker {
                Some(m) => m.unmask(&text),
                None => text,
            };
            // Apply only after all deltas arrive. A period at an SSE frame
            // boundary can be in the middle of a message.
            if kind == ConversationKind::InstantMessage {
                if let Some(prefix) = reply.trim_end().strip_suffix('。') {
                    if !prefix.is_empty() && !prefix.ends_with('。') {
                        reply.truncate(prefix.len());
                    }
                }
            }
            Ok(Action::Completed(reply))
        });
        Ok(())
    }
}
