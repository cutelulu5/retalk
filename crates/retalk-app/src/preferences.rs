//! Settings validation and credential handling shared by the CLI and GUI.
use retalk_core::{
    config::{store_local_secret, AppConfig},
    llm::{normalize_base_url, OpenAiClient},
    ProviderConfig,
};
use retalk_platform::{HotkeySpec, PlatformResult};
use std::{io, net::IpAddr, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};
use zeroize::Zeroizing;

/// Local servers can deliberately run without authentication. No network
/// request is made on startup or during --check.
fn validate_model(config: &AppConfig) -> PlatformResult<&ProviderConfig> {
    config.validate()?;
    HotkeySpec::parse(&config.hotkeys.trigger)?;
    let provider = config.active_provider()?;
    if provider.name.trim().is_empty() {
        return Err("请填写服务名称".into());
    }
    if provider.model.trim().is_empty() {
        return Err("请填写或选择模型".into());
    }
    let url = normalize_base_url(&provider.base_url)?;
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    let local = host.eq_ignore_ascii_case("localhost") || host.ends_with(".local")
        || match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
            Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
            Err(_) => !host.contains('.'),
        };
    if !local && provider.api_key_ref.is_empty() {
        return Err("请填写模型服务的 API Key 或环境变量引用".into());
    }
    Ok(provider)
}

pub async fn check_model(config: &AppConfig) -> PlatformResult<()> {
    validate_model(config)?.resolve_api_key().await?;
    Ok(())
}

#[derive(Clone)]
pub struct Form {
    pub config: AppConfig,
    pub key: Zeroizing<String>,
    pub blocked: String,
}

impl Form {
    pub fn new(config: AppConfig) -> Self {
        let key = Zeroizing::new(config.active_provider().expect("validated profile").api_key_ref.clone());
        let blocked = config.privacy.blocked_processes.join("，");
        Self { config, key, blocked }
    }

    pub fn provider_mut(&mut self) -> &mut ProviderConfig {
        self.config.providers.iter_mut()
            .find(|p| p.id == self.config.active_provider_id).expect("validated profile")
    }

    // Only validated references can enter AppConfig. A literal key is kept
    // separately until a successful, explicit save to the credential store.
    fn prepare(&mut self) -> PlatformResult<bool> {
        let key = self.key.trim();
        let raw = !key.is_empty() && !key.contains("://");
        let reference = if raw {
            if !key.bytes().all(|b| b.is_ascii_graphic()) {
                return Err("API Key 不能包含空格或非 ASCII 字符".into());
            }
            format!("keyring://retalk/{}", self.config.active_provider_id)
        } else {
            key.to_owned()
        };
        let p = self.provider_mut();
        p.name = p.name.trim().into();
        p.base_url = p.base_url.trim().into();
        p.model = p.model.trim().into();
        p.api_key_ref = reference;
        p.validate()?;
        self.config.hotkeys.trigger = self.config.hotkeys.trigger.trim().into();
        self.config.privacy.blocked_processes = self.blocked
            .split([',', '，', ';', '；', '\n'])
            .map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
        Ok(raw)
    }

    /// Test exactly the values currently in the form, including an unsaved
    /// credential. The models endpoint also works before a model is chosen.
    pub async fn client(mut self) -> PlatformResult<OpenAiClient> {
        let raw = self.prepare()?;
        let provider = self.config.active_provider()?;
        Ok(if raw {
            OpenAiClient::with_temporary_key(provider, self.key.trim())?
        } else {
            OpenAiClient::new(provider).await?
        })
    }

    pub async fn save(mut self) -> PlatformResult<AppConfig> {
        let raw = self.prepare()?;
        let provider = validate_model(&self.config)?;
        if raw {
            let reference = store_key(provider, self.key.trim()).await?;
            self.provider_mut().api_key_ref = reference;
        } else {
            provider.resolve_api_key().await?;
        }
        self.config.save()?;
        Ok(self.config)
    }
}

async fn store_key(provider: &ProviderConfig, key: &str) -> PlatformResult<String> {
    // prepare() has already validated the candidate keyring reference. A
    // successful command alone does not guarantee the new value is readable.
    let verified = timeout(Duration::from_secs(15), async {
        store_keyring(&provider.id, key).await.is_ok()
            && matches!(provider.resolve_api_key().await, Ok(Some(saved)) if saved.expose_secret() == key)
    }).await.unwrap_or(false);
    if verified {
        return Ok(provider.api_key_ref.clone());
    }
    store_local_secret(&provider.id, key)?;
    Ok(format!("local://retalk/{}", provider.id))
}

async fn store_keyring(account: &str, key: &str) -> io::Result<()> {
    // Match retalk-core's lookup attributes/backend. Never send the key in
    // argv, an environment variable, captured output, or an error message.
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("secret-tool");
        cmd.args(["store", "--label=ReTalk", "service", "retalk", "username", account]);
        match write_stdin(&mut cmd, key, false).await {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            result => return result,
        }
    }
    let backend = if cfg!(windows) {
        "keyring.backends.Windows.WinVaultKeyring"
    } else {
        "keyring.backends.SecretService.Keyring"
    };
    let mut cmd = Command::new("keyring");
    cmd.args(["-b", backend, "set", "retalk", account]);
    write_stdin(&mut cmd, key, true).await
}

async fn write_stdin(cmd: &mut Command, key: &str, newline: bool) -> io::Result<()> {
    let mut child = cmd.kill_on_drop(true).stdin(Stdio::piped())
        .stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let mut input = child.stdin.take().ok_or_else(|| io::Error::other("missing stdin"))?;
    input.write_all(key.as_bytes()).await?;
    if newline {
        input.write_all(b"\n").await?;
    }
    drop(input);
    if !child.wait().await?.success() {
        return Err(io::Error::other("credential store unavailable"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use retalk_core::RelationshipRole;

    #[tokio::test]
    async fn local_no_auth_remote_credentials_and_model_required() {
        let mut cfg = AppConfig::default();
        check_model(&cfg).await.unwrap();
        cfg.providers[0].base_url = "https://example.org".into();
        assert!(check_model(&cfg).await.is_err());
        cfg.providers[0].api_key_ref = "env://CARGO_PKG_VERSION".into();
        check_model(&cfg).await.unwrap();
        cfg.providers[0].model.clear();
        assert!(check_model(&cfg).await.is_err());
        Form::new(cfg).client().await.unwrap();
    }

    #[tokio::test]
    async fn never_serializes_raw_input_and_preserves_other_settings() {
        let mut form = Form::new(AppConfig::default());
        form.key = Zeroizing::new("sk-unsaved-example".into());
        form.blocked = " ssh, KeePassXC； My App\nfoo.exe ".into();
        form.config.default_role = RelationshipRole::Leader;
        form.clone().client().await.unwrap();
        assert!(form.prepare().unwrap());
        assert_eq!(form.config.privacy.blocked_processes, ["ssh","KeePassXC","My App","foo.exe"]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        form.config.save_to(&path).unwrap();
        let contents = std::fs::read_to_string(&path).unwrap();
        assert!(!contents.contains("sk-unsaved-example"));
        assert!(contents.contains("keyring://retalk/local-ollama"));
        assert_eq!(AppConfig::load_from(&path).unwrap(), form.config);
        form.config.hotkeys.trigger = "Alt+Tab".into();
        assert!(validate_model(&form.config).is_err());
    }

    #[cfg(any(target_os = "linux", windows))]
    #[tokio::test]
    async fn save_prefers_verified_keyring_and_falls_back_to_a_local_reference() {
        use std::{env, fs};
        const CASE: &str = "RETALK_TEST_CREDENTIAL_CASE";
        // Run the real save and lookup commands in isolated child processes.
        // Never change the test runner's PATH or point it at a real keyring.
        let Ok(case) = env::var(CASE) else {
            #[cfg(target_os = "linux")]
            let cases = ["missing", "locked", "unreadable", "stale", "verified", "keyring-cli"];
            #[cfg(not(target_os = "linux"))]
            let cases = ["missing"];
            for case in cases {
                let root = tempfile::tempdir().unwrap();
                #[cfg(target_os = "linux")]
                if case != "missing" {
                    use std::os::unix::fs::PermissionsExt;
                    let tool = root.path().join(if case == "keyring-cli" { "keyring" } else { "secret-tool" });
                    fs::write(&tool, r#"#!/bin/sh
if [ "$RETALK_TEST_CREDENTIAL_CASE" = keyring-cli ]; then
    [ "$1" = -b ] && [ "$2" = keyring.backends.SecretService.Keyring ] || exit 1
    shift 2
fi
case "$1" in
    store|set)
        [ "$RETALK_TEST_CREDENTIAL_CASE" != locked ] || exit 1
        IFS= read -r key
        [ "$key" = sk-form-example ] || exit 1
        ;;
    lookup|get)
        case "$RETALK_TEST_CREDENTIAL_CASE" in
            verified|keyring-cli) echo sk-form-example ;;
            stale) echo sk-previous ;;
            *) exit 1 ;;
        esac ;;
    *) exit 1 ;;
esac
"#).unwrap();
                    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
                }
                let output = std::process::Command::new(env::current_exe().unwrap())
                    .args(["--exact", "preferences::tests::save_prefers_verified_keyring_and_falls_back_to_a_local_reference"])
                    .env(CASE, case)
                    .env("PATH", root.path())
                    .env("XDG_CONFIG_HOME", root.path())
                    .env("APPDATA", root.path())
                    .output().unwrap();
                assert!(output.status.success(), "{case}: {output:?}");
                assert!(root.path().join("retalk/config.toml").is_file());
            }
            return;
        };
        let mut form = Form::new(AppConfig::default());
        form.provider_mut().base_url = "https://example.org".into();
        form.key = Zeroizing::new(" sk-form-example ".into());
        let saved = form.save().await.unwrap();
        let cfg = AppConfig::load().unwrap();
        assert_eq!(cfg, saved);
        let provider = cfg.active_provider().unwrap();
        let local = !matches!(case.as_str(), "verified" | "keyring-cli");
        let scheme = if local { "local" } else { "keyring" };
        assert_eq!(provider.api_key_ref, format!("{scheme}://retalk/local-ollama"));
        let path = AppConfig::path().unwrap();
        assert_eq!(path.with_file_name("secrets.toml").is_file(), local);
        assert!(!fs::read_to_string(path).unwrap().contains("sk-form-example"));
        assert_eq!(provider.resolve_api_key().await.unwrap().unwrap().expose_secret(), "sk-form-example");
        assert_eq!(Form::new(cfg).save().await.unwrap(), saved);
    }
}
