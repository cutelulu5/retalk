use super::{config_dir, write_private, ConfigError, ProviderConfig};
use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::Path,
};
#[cfg(not(windows))]
use std::{process::{Output, Stdio}, time::Duration};
#[cfg(not(windows))]
use tokio::{process::Command, time::timeout};
use zeroize::Zeroizing;

/// A resolved credential exists only in memory, outside the serializable config.
pub struct ApiKey(Zeroizing<String>);

impl ApiKey {
    pub fn expose_secret(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey([redacted])")
    }
}

pub(super) enum Reference<'a> {
    None,
    Env(&'a str),
    Keyring(&'a str),
    Local(&'a str),
}

fn validate_account(account: &str) -> Result<(), ConfigError> {
    if account.is_empty() || account.starts_with('-')
        || !account.bytes().all(|c| c.is_ascii_alphanumeric() || b"_.-@".contains(&c))
    {
        return Err(ConfigError::InvalidKeyRef);
    }
    Ok(())
}

fn valid_key(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_graphic())
}

pub(super) fn parse(reference: &str) -> Result<Reference<'_>, ConfigError> {
    if reference.is_empty() {
        return Ok(Reference::None);
    }
    if let Some(name) = reference.strip_prefix("env://") {
        if !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Ok(Reference::Env(name));
        }
    }
    if let Some(account) = reference.strip_prefix("keyring://retalk/") {
        validate_account(account)?;
        return Ok(Reference::Keyring(account));
    }
    if let Some(account) = reference.strip_prefix("local://retalk/") {
        validate_account(account)?;
        return Ok(Reference::Local(account));
    }
    Err(ConfigError::InvalidKeyRef)
}

type LocalSecrets = BTreeMap<String, Zeroizing<String>>;

fn load_local(path: &Path) -> Result<LocalSecrets, ConfigError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(LocalSecrets::new()),
        Err(e) => return Err(e.into()),
        Ok(meta) if !meta.is_file() => return Err(ConfigError::InvalidSecrets),
        Ok(_) => {}
    }
    let raw = Zeroizing::new(fs::read_to_string(path)?);
    // TOML errors can include the entire line containing a secret.
    toml::from_str(&raw).map_err(|_| ConfigError::InvalidSecrets)
}

/// Store a key separately from config.toml, preserving other accounts.
pub fn store_local_secret(account: &str, value: &str) -> Result<(), ConfigError> {
    store_local_secret_in(&config_dir()?, account, value)
}

pub(super) fn store_local_secret_in(dir: &Path, account: &str, value: &str) -> Result<(), ConfigError> {
    validate_account(account)?;
    if !valid_key(value) {
        return Err(ConfigError::LocalKeyUnavailable);
    }
    let path = dir.join("secrets.toml");
    let mut secrets = load_local(&path)?;
    secrets.insert(account.to_owned(), Zeroizing::new(value.to_owned()));
    let raw = Zeroizing::new(toml::to_string(&secrets).map_err(|_| ConfigError::InvalidSecrets)?);
    write_private(&path, raw.as_bytes())
}

/// Read a local credential without exposing its value via Debug or AppConfig.
pub fn read_local_secret(account: &str) -> Result<ApiKey, ConfigError> {
    read_local_secret_in(&config_dir()?, account)
}

pub(super) fn read_local_secret_in(dir: &Path, account: &str) -> Result<ApiKey, ConfigError> {
    validate_account(account)?;
    load_local(&dir.join("secrets.toml"))?
        .remove(account)
        .filter(|value| valid_key(value))
        .map(ApiKey)
        .ok_or(ConfigError::LocalKeyUnavailable)
}

impl ProviderConfig {
    /// Resolve only the selected store. Fallback happens on an explicit save.
    pub async fn resolve_api_key(&self) -> Result<Option<ApiKey>, ConfigError> {
        let (value, invalid) = match parse(&self.api_key_ref)? {
            Reference::None => return Ok(None),
            Reference::Env(name) => (
                std::env::var(name).map_err(|_| ConfigError::InvalidEnvKey)?,
                ConfigError::InvalidEnvKey,
            ),
            Reference::Keyring(account) => {
                (read_keyring(account).await?, ConfigError::KeyringUnavailable)
            }
            Reference::Local(account) => return read_local_secret(account).map(Some),
        };
        let value = Zeroizing::new(value);
        if !valid_key(&value) {
            return Err(invalid);
        }
        Ok(Some(ApiKey(value)))
    }
}

#[cfg(windows)]
fn vault_entry(account: &str) -> Result<keyring::Entry, ConfigError> {
    validate_account(account)?;
    keyring::Entry::new_with_target(&format!("ReTalk/{account}"), "retalk", account)
        .map_err(|_| ConfigError::KeyringUnavailable)
}

#[cfg(windows)]
pub async fn store_windows_secret(account: &str, key: &str) -> Result<(), ConfigError> {
    let entry = vault_entry(account)?;
    if !valid_key(key) {
        return Err(ConfigError::KeyringUnavailable);
    }
    let value = Zeroizing::new(key.to_owned());
    tokio::task::spawn_blocking(move || entry.set_password(&value))
        .await.map_err(|_| ConfigError::KeyringUnavailable)?
        .map_err(|_| ConfigError::KeyringUnavailable)
}

#[cfg(windows)]
async fn read_keyring(account: &str) -> Result<String, ConfigError> {
    let entry = vault_entry(account)?;
    tokio::task::spawn_blocking(move || entry.get_password())
        .await.map_err(|_| ConfigError::KeyringUnavailable)?
        .map_err(|_| ConfigError::KeyringUnavailable)
}

#[cfg(not(windows))]
async fn read_keyring(account: &str) -> Result<String, ConfigError> {
    // libsecret uses the same "service" and "username" attributes as the
    // Secret Service keyring backend. Fall back only if the command is absent.
    #[cfg(target_os = "linux")]
    {
        let mut command = Command::new("secret-tool");
        command.args(["lookup", "service", "retalk", "username", account]);
        match run(&mut command).await {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            result => return decode(result),
        }
    }
    // Pin the backend explicitly, so a CLI configured for plaintext storage
    // cannot accidentally be used. No shell, key in argv or captured stderr.
    let backend = if cfg!(target_os = "linux") {
        "keyring.backends.SecretService.Keyring"
    } else {
        return Err(ConfigError::KeyringUnavailable);
    };
    let mut command = Command::new("keyring");
    command.args(["-b", backend, "get", "retalk", account]);
    decode(run(&mut command).await)
}

#[cfg(not(windows))]
async fn run(command: &mut Command) -> io::Result<Output> {
    command.stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    timeout(Duration::from_secs(10), command.output())
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

#[cfg(not(windows))]
fn decode(result: io::Result<Output>) -> Result<String, ConfigError> {
    let output = result.map_err(|_| ConfigError::KeyringUnavailable)?;
    let bytes = Zeroizing::new(output.stdout);
    if !output.status.success() {
        return Err(ConfigError::KeyringUnavailable);
    }
    let value = std::str::from_utf8(&bytes)
        .map_err(|_| ConfigError::KeyringUnavailable)?;
    Ok(value.trim_end_matches(['\r', '\n']).to_owned())
}
