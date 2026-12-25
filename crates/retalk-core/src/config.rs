//! TOML preferences, credential references and a separate hashed role map.
//! File IO is synchronous. Resolving a key may wait for a desktop unlock dialog.

mod secrets;
#[cfg(test)]
mod tests;
pub use crate::types::ProviderConfig;
#[cfg(windows)]
pub use secrets::store_windows_secret;
pub use secrets::{read_local_secret, store_local_secret, ApiKey};

use crate::{llm::normalize_base_url, RelationshipRole};
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("找不到用户配置目录，请设置 XDG_CONFIG_HOME 或 APPDATA")]
    NoConfigDir,
    #[error("无法读写 ReTalk 配置文件：{0}")]
    Io(#[from] io::Error),
    // A TOML decoder's Display can quote the whole offending line, possibly a key.
    #[error("config.toml 格式不正确，请检查配置项名称和类型")]
    InvalidToml,
    #[error("请检查回复身份，每项回复风格最多 2000 字")]
    InvalidStyle,
    #[error("聊天账号分组应为 1 到 40 个字符，请勿输入换行或控制字符")]
    InvalidProfileAccount,
    #[error("角色记忆文件格式不正确")]
    InvalidRoles,
    #[error(
        "服务商 ID 不可为空或重复，active_provider_id 必须指向已有服务商"
    )]
    InvalidProvider,
    #[error(
        "服务地址需要使用 http(s) 且不能包含密码、查询参数或片段"
    )]
    InvalidUrl,
    #[error(
        "temperature 需在 0 到 2 之间"
    )]
    InvalidGeneration,
    #[error(
        "自定义请求头无效。请通过 api_key_ref 配置认证，不要覆盖连接或协议头"
    )]
    InvalidHeader,
    #[error(
        "api_key_ref 仅支持 env://变量名、keyring://retalk/账户名、local://retalk/账户名或空字符串。请勿粘贴密钥"
    )]
    InvalidKeyRef,
    #[error("密钥环境变量不存在、为空或包含非法字符")]
    InvalidEnvKey,
    #[error(
        "无法读取系统凭据。请解锁凭据库并确认账户，或重新填写密钥或 env:// 引用"
    )]
    KeyringUnavailable,
    #[error("secrets.toml 格式不正确，请检查本机私有凭据文件")]
    InvalidSecrets,
    #[error("本机私有凭据缺失或无效，请重新填写 API Key 并保存")]
    LocalKeyUnavailable,
}

// Old settings and profile snapshots contain a boolean or null. Discard it on
// read so it cannot affect equality, style selection or future saves.
pub(crate) fn ignore_period<'de, D: serde::Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    Option::<bool>::deserialize(d).map(drop)
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleStyle {
    pub text: String,
    #[serde(rename = "omit_period", skip_serializing, deserialize_with = "ignore_period")]
    pub _legacy_period: (),
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReplyStyles {
    pub general: String,
    pub roles: BTreeMap<String, RoleStyle>,
    #[serde(rename = "omit_period", skip_serializing, deserialize_with = "ignore_period")]
    pub _legacy_period: (),
}

impl ReplyStyles {
    pub fn key(role: &RelationshipRole) -> String {
        match role {
            RelationshipRole::Auto => "Auto".into(),
            RelationshipRole::Client => "Client".into(),
            RelationshipRole::Leader => "Leader".into(),
            RelationshipRole::Vendor => "Vendor".into(),
            RelationshipRole::Colleague => "Colleague".into(),
            RelationshipRole::Named(id) => format!("Named:{id}"),
            RelationshipRole::Custom(_) => "Custom".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub style: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    #[serde(default)]
    pub config_version: u32,
    pub active_provider_id: String,
    pub providers: Vec<ProviderConfig>,
    pub default_role: RelationshipRole,
    pub identities: Vec<Identity>,
    pub styles: ReplyStyles,
    pub profiles: crate::profiles::ProfileSettings,
    pub input_chars: usize,
    pub hotkeys: HotkeyConfig,
    pub privacy: PrivacyConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        let local = ProviderConfig::default();
        Self {
            config_version: 1,
            active_provider_id: local.id.clone(),
            providers: vec![local],
            default_role: RelationshipRole::Auto,
            identities: Vec::new(),
            styles: ReplyStyles::default(),
            profiles: Default::default(),
            input_chars: 0,
            hotkeys: HotkeyConfig::default(),
            privacy: PrivacyConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HotkeyConfig {
    pub trigger: String,
    pub accept: String,
    pub cancel: String,
    pub regenerate: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            trigger: "Alt+R".into(),
            accept: "Tab".into(),
            cancel: "Esc".into(),
            regenerate: "Ctrl+R".into(),
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PrivacyConfig {
    pub pii_masking: bool,
    pub blocked_processes: Vec<String>,
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            pii_masking: false,
            blocked_processes: ["1Password", "KeePass", "KeePassXC", "ssh"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

impl PrivacyConfig {
    pub fn is_blocked(&self, process: &str) -> bool {
        fn name(process: &str) -> String {
            let basename = process
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            basename.trim_end_matches(".exe").to_owned()
        }
        let process = name(process);
        self.blocked_processes.iter().any(|blocked| name(blocked) == process)
    }
}

pub fn config_dir() -> Result<PathBuf, ConfigError> {
    // dirs honours absolute XDG_CONFIG_HOME and falls back to ~/.config on Linux.
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(dirs::config_dir);
    #[cfg(not(windows))]
    let root = dirs::config_dir();
    Ok(root.ok_or(ConfigError::NoConfigDir)?.join("retalk"))
}

impl ProviderConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.id.trim().is_empty() {
            return Err(ConfigError::InvalidProvider);
        }
        normalize_base_url(&self.base_url)?;
        if !(0.0..=2.0).contains(&self.temperature) {
            return Err(ConfigError::InvalidGeneration);
        }
        secrets::parse(&self.api_key_ref)?;
        const RESERVED: &[&str] = &[
            "host", "content-length", "content-type", "connection", "transfer-encoding",
            "cookie", "set-cookie", "accept", "proxy-connection", "upgrade",
        ];
        const SENSITIVE: &[&str] = &[
            "authorization", "api-key", "apikey", "api_key", "token", "secret", "password",
        ];
        let mut names = HashSet::new();
        for (name, value) in &self.custom_headers {
            let header = HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| ConfigError::InvalidHeader)?;
            let name = header.as_str();
            if RESERVED.contains(&name)
                || SENSITIVE.iter().any(|kw| name.contains(kw))
                || !names.insert(header)
                || HeaderValue::from_str(value).is_err()
            {
                return Err(ConfigError::InvalidHeader);
            }
        }
        Ok(())
    }
}

impl AppConfig {
    pub fn has_role(&self, role: &RelationshipRole) -> bool {
        !matches!(role, RelationshipRole::Named(id) if !self.identities.iter().any(|i| &i.id == id))
    }

    pub fn prompt_role(&self, role: &RelationshipRole) -> RelationshipRole {
        if let RelationshipRole::Named(id) = role {
            return self.identities.iter().find(|i| &i.id == id)
                .map(|i| RelationshipRole::Custom(format!("身份：{}\n回复风格：{}", i.name, i.style)))
                .unwrap_or_default();
        }
        role.clone()
    }


    pub fn path() -> Result<PathBuf, ConfigError> {
        Ok(config_dir()?.join("config.toml"))
    }

    pub fn active_provider(&self) -> Result<&ProviderConfig, ConfigError> {
        self.providers
            .iter()
            .find(|p| p.id == self.active_provider_id)
            .ok_or(ConfigError::InvalidProvider)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.active_provider()?;
        if !self.profiles.valid_account() { return Err(ConfigError::InvalidProfileAccount); }
        let mut keys = HashSet::new();
        let mut names = HashSet::new();
        if !self.has_role(&self.default_role) || self.identities.iter().any(|i| {
            i.id.is_empty() || !keys.insert(&i.id) || !names.insert(i.name.trim())
                || i.name.trim().is_empty() || i.name.chars().count() > 24
                || i.style.trim().is_empty() || i.style.chars().count() > 2000
        }) {
            return Err(ConfigError::InvalidRoles);
        }
        if self.styles.general.chars().count() > 2000 || self.styles.roles.iter().any(|(key, value)| {
            value.text.chars().count() > 2000 ||
                !(matches!(key.as_str(), "Auto" | "Client" | "Leader" | "Vendor" | "Colleague" | "Custom")
                    || self.identities.iter().any(|i| Some(i.id.as_str()) == key.strip_prefix("Named:")))
        }) {
            return Err(ConfigError::InvalidStyle);
        }
        let mut ids = HashSet::new();
        for provider in &self.providers {
            if !ids.insert(&provider.id) {
                return Err(ConfigError::InvalidProvider);
            }
            provider.validate()?;
        }
        Ok(())
    }

    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from(Self::path()?)
    }

    /// A missing file means first launch. Never silently reset a damaged file.
    pub fn load_from(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let Some(raw) = read_optional(path.as_ref())? else {
            return Ok(Self::default())
        };
        let mut config: Self = toml::from_str(&raw).map_err(|_| ConfigError::InvalidToml)?;
        // v0 saved both defaults even though neither was editable in the UI.
        // Migrate that exact pair once. Never write back on load or --check.
        if config.config_version == 0 {
            let defaults = ProviderConfig::default();
            for provider in &mut config.providers {
                if (provider.max_tokens, provider.timeout_ms) == (512, 20_000) {
                    provider.max_tokens = defaults.max_tokens;
                    provider.timeout_ms = defaults.timeout_ms;
                }
            }
            config.config_version = 1;
        }
        config.validate()?;
        Ok(config)
    }

    pub fn save(&self) -> Result<(), ConfigError> {
        self.save_to(Self::path()?)
    }

    pub fn save_to(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        self.validate()?;
        let raw = toml::to_string_pretty(self).map_err(|_| ConfigError::InvalidToml)?;
        write_private(path.as_ref(), raw.as_bytes())
    }
}

/// The map contains no raw window titles or chat history. Hashing is for
/// stable indexing, not encryption. An explicit Auto clears a previous choice.
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RoleMemory(BTreeMap<String, RelationshipRole>);

impl RoleMemory {
    fn key(app_name: &str, contact_name: &str) -> String {
        let mut hash = Sha256::new();
        let app = app_name.trim().to_ascii_lowercase();
        // A length prefix distinguishes ("ab", "c") from ("a", "bc").
        hash.update((app.len() as u64).to_be_bytes());
        hash.update(app.as_bytes());
        hash.update(contact_name.trim().as_bytes());
        format!("{:x}", hash.finalize())
    }

    pub fn remember(
        &mut self,
        app_name: &str,
        contact_name: &str,
        role: RelationshipRole,
    ) {
        if app_name.trim().is_empty() || contact_name.trim().is_empty() {
            return;
        }
        let key = Self::key(app_name, contact_name);
        if role == RelationshipRole::Auto {
            self.0.remove(&key);
        } else {
            self.0.insert(key, role);
        }
    }

    pub fn lookup(
        &self,
        app_name: &str,
        contact_name: &str,
    ) -> Option<&RelationshipRole> {
        self.0.get(&Self::key(app_name, contact_name))
    }

    pub fn path() -> Result<PathBuf, ConfigError> {
        Ok(config_dir()?.join("roles.json"))
    }

    pub fn load() -> Result<Self, ConfigError> {
        Self::load_from(Self::path()?)
    }

    pub fn load_from(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let Some(raw) = read_optional(path.as_ref())? else {
            return Ok(Self::default())
        };
        let roles: Self = serde_json::from_str(&raw)
            .map_err(|_| ConfigError::InvalidRoles)?;
        if roles
            .0
            .keys()
            .any(|k| k.len() != 64 || !k.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(ConfigError::InvalidRoles);
        }
        Ok(roles)
    }

    pub fn save(&self) -> Result<(), ConfigError> {
        self.save_to(Self::path()?)
    }

    pub fn save_to(&self, path: impl AsRef<Path>) -> Result<(), ConfigError> {
        let raw = serde_json::to_vec_pretty(self)
            .map_err(|_| ConfigError::InvalidRoles)?;
        write_private(path.as_ref(), &raw)
    }
}

fn read_optional(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn write_private(path: &Path, data: &[u8]) -> Result<(), ConfigError> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)?;
    // Set the mode on the open file before writing, even with a restrictive
    // umask. Persist in the same directory for an atomic replacement.
    let mut temp = NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file().set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temp.write_all(data)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
