//! Optional per-contact writing preferences. The database is intentionally
//! separate from exported preferences, the role map and the model credentials.
mod store;
mod style;
#[cfg(test)]
mod tests;

use crate::{
    layout_parser::{direct_contact, ChatArea},
    ChatContext, OcrBox,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use store::{ContactBook, ProfileError};
pub use style::{Length, Style, Tone, Traits};

/// Safe to show in the preview without retaining OCR text or candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileSkip {
    Disabled,
    Unsupported,
    NotPrivate,
    UnclearHeader,
    NoMessages,
    OcrUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProfileSettings {
    pub enabled: bool,
    /// Manual IM account namespace. OCR cannot read a stable account ID.
    pub account: String,
}

impl Default for ProfileSettings {
    fn default() -> Self {
        Self { enabled: false, account: "默认".into() }
    }
}

impl ProfileSettings {
    pub fn valid_account(&self) -> bool {
        !self.account.trim().is_empty()
            && self.account.chars().count() <= 40
            && !self.account.chars().any(char::is_control)
    }

    pub fn identify(&self, chat: &ChatContext, area: Option<ChatArea>, boxes: &[OcrBox]) -> Option<Contact> {
        self.identify_with_reason(chat, area, boxes).ok()
    }

    pub fn identify_with_reason(
        &self, chat: &ChatContext, area: Option<ChatArea>, boxes: &[OcrBox],
    ) -> Result<Contact, ProfileSkip> {
        if !self.enabled || !self.valid_account() {
            return Err(ProfileSkip::Disabled);
        }
        let app = ChatArea::messenger_id(&chat.app_name).ok_or(ProfileSkip::Unsupported)?;
        let name = direct_contact(chat, area, boxes, app)?;
        Ok(Contact { app: app.into(), account: self.account.trim().into(), name: name.into() })
    }

    /// Keep existing role choices for the default account, but never import
    /// those names into an explicitly separated work or personal account.
    pub fn role_app(&self, app: &str) -> String {
        if self.account.trim() == "默认" {
            app.into()
        } else {
            // The legacy role index lowercases its application argument.
            let account = Sha256::digest(self.account.trim().as_bytes());
            format!("{}\0{account:x}", ChatArea::messenger_id(app).unwrap_or(app.trim()))
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Contact {
    app: String,
    account: String,
    name: String,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Learn,
    Manual,
    Off,
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub mode: Mode,
    pub text: String,
    #[serde(rename = "omit_period", skip_serializing, deserialize_with = "crate::config::ignore_period")]
    pub _legacy_period: (),
}

/// Contains only the matched contact's preferences and coarse styles. No IDs,
/// salts, counts or names are needed in the style section of the prompt.
#[derive(Clone, Default)]
pub struct Personalization {
    pub preferences: Preferences,
    pub traits: Traits,
}

impl Personalization {
    pub fn is_active(&self) -> bool {
        self.preferences.mode != Mode::Off
            && (!self.preferences.text.trim().is_empty() || self.traits != Traits::default())
    }
}

/// Management view without the local deduplication key or message tags.
#[derive(Clone, Serialize)]
pub struct Profile {
    pub id: i64,
    pub account: String,
    pub app: String,
    pub name: String,
    pub preferences: Preferences,
    pub counts: [usize; 2],
    pub me: String,
    pub peer: String,
    #[serde(skip)]
    pub traits: Traits,
}

impl Profile {
    pub fn personalization(&self) -> Personalization {
        Personalization {
            preferences: self.preferences.clone(),
            traits: if self.preferences.mode == Mode::Learn {
                self.traits.clone()
            } else {
                Traits::default()
            },
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Manage {
    List { account: String },
    Update { account: String, id: i64, preferences: Preferences },
    Reset { account: String, id: i64 },
    Delete { account: String, id: i64 },
}

impl Manage {
    pub fn account(&self) -> &str {
        match self {
            Self::List { account }
            | Self::Update { account, .. }
            | Self::Delete { account, .. }
            | Self::Reset { account, .. } => account.trim(),
        }
    }
}
