mod schema;
use super::{style::Observations, Contact, Manage, Mode, Preferences, Profile, ProfileSettings};
use crate::ChatMessage;
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use std::{
    io,
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProfileError {
    #[error("无法读写本机联系人画像，请检查文件权限")]
    Io(#[from] io::Error),
    #[error("本机联系人画像数据库不可用，请稍后重试")]
    Database(#[from] rusqlite::Error),
    #[error("联系人画像数据格式有误")]
    Invalid(#[from] serde_json::Error),
    #[error("联系人已变更，请刷新列表")]
    Missing,
    #[error("请检查账号分组和联系人偏好，每项偏好最多 2000 字")]
    InvalidInput,
}

type Result<T> = std::result::Result<T, ProfileError>;

#[derive(Clone)]
pub struct ContactBook(PathBuf);

struct Row {
    id: i64,
    contact: Contact,
    preferences: Preferences,
    secret: Vec<u8>,
    observations: Observations,
}

impl Row {
    fn view(self) -> Profile {
        let traits = self.observations.traits();
        Profile {
            id: self.id,
            app: self.contact.app,
            account: self.contact.account,
            name: self.contact.name,
            preferences: self.preferences,
            counts: self.observations.counts(),
            me: traits.me.as_ref().map(|s| s.summary()).unwrap_or_default(),
            peer: traits.peer.as_ref().map(|s| s.summary()).unwrap_or_default(),
            traits,
        }
    }

    fn load(row: &rusqlite::Row<'_>) -> Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            contact: Contact { account: row.get(1)?, app: row.get(2)?, name: row.get(3)? },
            preferences: serde_json::from_str(&row.get::<_, String>(4)?)?,
            secret: row.get(5)?,
            observations: serde_json::from_str(&row.get::<_, String>(6)?)?,
        })
    }
}

const SELECT: &str = "SELECT id, account, app, name, prefs, secret, evidence FROM contacts";

impl ContactBook {
    pub fn beside(roles_path: &Path) -> Self {
        Self(roles_path.with_file_name("reply-contacts.sqlite3"))
    }

    /// Exactly one observation per fresh capture. Regeneration re-reads the row
    /// so a concurrent edit or deletion takes effect without relearning.
    pub fn visit(&self, contact: &Contact, messages: Option<&[ChatMessage]>) -> Result<Option<Profile>> {
        let mut db = self.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let args = params![contact.account, contact.app, contact.name];
        if messages.is_some() {
            tx.execute(
                "INSERT OR IGNORE INTO contacts(account,app,name,secret) VALUES(?1,?2,?3,randomblob(32))",
                args,
            )?;
        }
        let Some(mut row) = tx
            .query_row(&format!("{SELECT} WHERE account=?1 AND app=?2 AND name=?3"), args, |r| {
                Ok(Row::load(r))
            })
            .optional()?
            .transpose()?
        else {
            return Ok(None);
        };
        if let Some(msgs) = messages {
            if row.preferences.mode == Mode::Learn && row.observations.observe(&row.secret, msgs) {
                tx.execute(
                    "UPDATE contacts SET evidence=?1 WHERE id=?2",
                    params![serde_json::to_string(&row.observations)?, row.id],
                )?;
            }
        }
        tx.commit()?;
        Ok(Some(row.view()))
    }

    /// Insertion into the editor is not evidence that a message was sent.
    /// Only remember a local exclusion tag for a later visible outgoing bubble.
    pub fn exclude_inserted(&self, id: i64, text: &str) -> Result<()> {
        let mut db = self.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], |r| Ok(Row::load(r)))
            .optional()?
            .transpose()?;
        if let Some(mut row) = row.filter(|r| r.preferences.mode == Mode::Learn) {
            row.observations.exclude_inserted(&row.secret, text);
            tx.execute(
                "UPDATE contacts SET evidence=?1 WHERE id=?2",
                params![serde_json::to_string(&row.observations)?, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn manage(&self, request: Manage) -> Result<Vec<Profile>> {
        let account = request.account().to_owned();
        if !(ProfileSettings { account: account.clone(), ..Default::default() }).valid_account() {
            return Err(ProfileError::InvalidInput);
        }
        if !self.0.try_exists()? && matches!(request, Manage::List { .. }) {
            return Ok(Vec::new());
        }
        let mut db = self.open()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match request {
            Manage::List { .. } => (),
            Manage::Update { id, mut preferences, .. } => {
                preferences.text = preferences.text.trim().to_owned();
                if preferences.text.chars().count() > 2000 || preferences.text.contains('\0') {
                    return Err(ProfileError::InvalidInput);
                }
                if tx.execute(
                    "UPDATE contacts SET prefs=?1 WHERE id=?2 AND account=?3",
                    params![serde_json::to_string(&preferences)?, id, account],
                )? == 0
                {
                    return Err(ProfileError::Missing);
                }
            }
            Manage::Reset { id, .. } | Manage::Delete { id, .. } => {
                let sql = if matches!(request, Manage::Delete { .. }) {
                    "DELETE FROM contacts WHERE id=?1 AND account=?2"
                } else {
                    "UPDATE contacts SET evidence='{}',secret=randomblob(32) WHERE id=?1 AND account=?2"
                };
                if tx.execute(sql, params![id, account])? == 0 {
                    return Err(ProfileError::Missing);
                }
            }
        }
        tx.commit()?;
        let mut query = db.prepare(&format!("{SELECT} WHERE account=?1 ORDER BY app,name"))?;
        let mut rows = query.query([account])?;
        let mut profiles = Vec::new();
        while let Some(row) = rows.next()? {
            profiles.push(Row::load(row)?.view());
        }
        Ok(profiles)
    }
}
