use super::*;
use tempfile::tempdir;

#[test]
fn config_round_trip_in_private_directory_and_atomic_overwrite() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("retalk/config.toml");
    let mut config = AppConfig::load_from(&path).unwrap();
    assert_eq!(config, AppConfig::default());
    assert!(!path.exists());
    config.hotkeys.trigger = "Ctrl+Alt+T".into();
    config.default_role = RelationshipRole::Leader;
    config.privacy.pii_masking = true;
    config
        .providers
        .push(ProviderConfig {
            name: "云服务".into(),
            id: "cloud".into(),
            base_url: "https://example.org/gateway/v1".into(),
            api_key_ref: "keyring://retalk/cloud".into(),
            custom_headers: [("X-Workspace".into(), "example".into())].into(),
            ..Default::default()
        });
    config.active_provider_id = "cloud".into();
    config.save_to(&path).unwrap();
    let loaded = AppConfig::load_from(&path).unwrap();
    assert_eq!(loaded, config);
    assert_eq!(loaded.active_provider().unwrap().name, "云服务");
    config.providers[1].api_key_ref = "env://RETALK_CLOUD_KEY".into();
    config.save_to(&path).unwrap();
    assert_eq!(AppConfig::load_from(&path).unwrap(), config);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        assert_eq!(fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o077, 0);
    }
}

#[test]
fn failed_validation_does_not_overwrite_or_expose_secrets() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    let mut config = AppConfig::default();
    config.save_to(&path).unwrap();
    let sentinel = "sk-unexpected-secret";
    config.providers[0].api_key_ref = sentinel.into();
    let err = config.save_to(&path).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidKeyRef));
    assert!(!format!("{config:?}{err:?}{err}").contains(sentinel));
    assert_eq!(AppConfig::load_from(&path).unwrap(), AppConfig::default());
    fs::write(&path, format!("[[providers]]\napi_key = '{sentinel}'")).unwrap();
    let err = AppConfig::load_from(&path).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidToml));
    assert!(!format!("{err:?}{err}").contains(sentinel));
}

#[test]
fn incomplete_config_inherits_defaults_but_inconsistent_providers_fail() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    fs::write(&path, "[hotkeys]\ntrigger = 'F12'\n").unwrap();
    let mut cfg = AppConfig::load_from(&path).unwrap();
    assert_eq!(cfg.hotkeys.trigger, "F12");
    assert_eq!(cfg.default_role, RelationshipRole::Auto);
    assert_eq!(cfg.hotkeys.cancel, "Esc");
    cfg.providers.push(ProviderConfig::default());
    assert!(matches!(cfg.validate(), Err(ConfigError::InvalidProvider)));
    cfg.providers.clear();
    assert!(matches!(cfg.validate(), Err(ConfigError::InvalidProvider)));
}

#[test]
fn header_url_and_reference_validation() {
    for name in [
        "authorization",
        "X-Api-Key",
        "Cookie",
        "Host",
        "content-length",
        "X-Auth-Token",
    ] {
        let p = ProviderConfig {
            custom_headers: [(name.into(), "hidden".into())].into(),
            ..Default::default()
        };
        assert!(matches!(p.validate(), Err(ConfigError::InvalidHeader)));
    }
    for invalid in [
        "env://",
        "env://5INVALID",
        "keyring://other/app",
        "keyring://retalk/--help",
        "keyring://retalk/a/b",
        "local://other/app",
        "local://retalk/",
        "local://retalk/--help",
        "local://retalk/a/b",
        "local://retalk/a b",
        "sk-plain",
    ] {
        assert!(secrets::parse(invalid).is_err());
    }
    let p = ProviderConfig {
        base_url: "https://user:password@example.com".into(),
        ..Default::default()
    };
    assert!(matches!(p.validate(), Err(ConfigError::InvalidUrl)));
    let p = ProviderConfig {
        temperature: f32::NAN,
        ..Default::default()
    };
    assert!(matches!(p.validate(), Err(ConfigError::InvalidGeneration)));
}

#[test]
fn local_secrets_keep_accounts_separate_and_config_contains_only_the_reference() {
    use secrets::{read_local_secret_in, store_local_secret_in};
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("retalk");
    let account = "work.1@team-x_y";
    let reference = format!("local://retalk/{account}");
    assert!(matches!(secrets::parse(&reference), Ok(secrets::Reference::Local(a)) if a == account));
    assert!(read_local_secret_in(&dir, account).is_err());
    for invalid in ["", "-bad", "../other", "a b"] {
        assert!(store_local_secret_in(&dir, invalid, "sk-example").is_err());
        assert!(read_local_secret_in(&dir, invalid).is_err());
    }
    for invalid in ["", "sk- x", "sk-x\n", "中文"] {
        assert!(store_local_secret_in(&dir, account, invalid).is_err());
    }
    assert!(!dir.exists());
    store_local_secret_in(&dir, account, "sk-old").unwrap();
    store_local_secret_in(&dir, "other", "sk-other").unwrap();
    store_local_secret_in(&dir, account, "sk-new").unwrap();
    let key = read_local_secret_in(&dir, account).unwrap();
    assert_eq!(key.expose_secret(), "sk-new");
    assert!(!format!("{key:?}").contains("sk-new"));
    assert_eq!(read_local_secret_in(&dir, "other").unwrap().expose_secret(), "sk-other");
    let mut cfg = AppConfig::default();
    cfg.providers[0].api_key_ref = reference.clone();
    let path = dir.join("config.toml");
    cfg.save_to(&path).unwrap();
    let raw = fs::read_to_string(&path).unwrap();
    assert!(raw.contains(&reference) && !raw.contains("sk-"));
    assert_eq!(AppConfig::load_from(&path).unwrap(), cfg);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn local_secrets_replace_atomically_with_private_permissions() {
    use std::os::unix::fs::MetadataExt;
    let tmp = tempdir().unwrap();
    let dir = tmp.path().join("retalk");
    let path = dir.join("secrets.toml");
    secrets::store_local_secret_in(&dir, "work", "sk-first").unwrap();
    assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o7777, 0o700);
    let original = fs::File::open(&path).unwrap();
    assert_eq!(original.metadata().unwrap().mode() & 0o7777, 0o600);
    secrets::store_local_secret_in(&dir, "work", "sk-next").unwrap();
    let replacement = fs::metadata(&path).unwrap();
    assert_ne!(original.metadata().unwrap().ino(), replacement.ino());
    assert_eq!(replacement.mode() & 0o7777, 0o600);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn malformed_local_secrets_are_neither_exposed_nor_overwritten() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("secrets.toml");
    let damaged = "work = 'sk-unclosed";
    fs::write(&path, damaged).unwrap();
    let error = secrets::store_local_secret_in(tmp.path(), "work", "sk-new").unwrap_err();
    assert!(matches!(error, ConfigError::InvalidSecrets));
    assert!(!format!("{error:?}{error}").contains("sk-"));
    assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
    assert!(secrets::read_local_secret_in(tmp.path(), "work").is_err());
}

#[tokio::test]
async fn key_references_resolve_without_mutating_environment_or_using_real_credentials() {
    let mut p = ProviderConfig::default();
    assert!(p.resolve_api_key().await.unwrap().is_none());
    p.api_key_ref = "env://RETALK_TEST_NONEXISTENT_781EE173".into();
    assert!(matches!(p.resolve_api_key().await, Err(ConfigError::InvalidEnvKey)));
    p.api_key_ref = "env://CARGO_PKG_VERSION".into();
    let key = p.resolve_api_key().await.unwrap().unwrap();
    assert_eq!(key.expose_secret(), env!("CARGO_PKG_VERSION"));
    assert!(!format!("{key:?}").contains(key.expose_secret()));
}

#[test]
fn role_memory_is_namespaced_persistent_and_does_not_store_contact_names() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("roles.json");
    let mut roles = RoleMemory::load_from(&path).unwrap();
    let custom = RelationshipRole::Custom("简短有礼".into());
    roles.remember("WeChat", "王哥", RelationshipRole::Leader);
    roles.remember("QQ", "王哥", custom.clone());
    roles.remember("ab", "c", RelationshipRole::Vendor);
    roles.remember("a", "bc", RelationshipRole::Client);
    roles.remember("QQ", "  ", RelationshipRole::Client);
    roles.save_to(&path).unwrap();
    let raw = fs::read_to_string(&path).unwrap();
    assert!(!raw.contains("王哥") && !raw.contains("WeChat"));
    let mut roles = RoleMemory::load_from(&path).unwrap();
    assert_eq!(roles.lookup(" wechat ", " 王哥 "), Some(&RelationshipRole::Leader));
    assert_eq!(roles.lookup("QQ", "王哥"), Some(&custom));
    assert_eq!(roles.lookup("ab", "c"), Some(&RelationshipRole::Vendor));
    assert_eq!(roles.lookup("a", "bc"), Some(&RelationshipRole::Client));
    assert_eq!(roles.lookup("QQ", ""), None);
    roles.remember("QQ", "王哥", RelationshipRole::Auto);
    assert_eq!(roles.lookup("QQ", "王哥"), None);
    fs::write(&path, r#"{"name":"Leader"}"#).unwrap();
    assert!(matches!(RoleMemory::load_from(&path), Err(ConfigError::InvalidRoles)));
}

#[test]
fn standard_config_paths_and_denylist() {
    assert!(AppConfig::path().unwrap().ends_with("retalk/config.toml"));
    assert!(RoleMemory::path().unwrap().ends_with("retalk/roles.json"));
    let p = PrivacyConfig::default();
    assert!(p.is_blocked(r"C:\Program Files\KeePassXC.EXE"));
    assert!(p.is_blocked("/usr/bin/ssh"));
    assert!(!p.is_blocked("wechat"));
}

#[test]
fn upgrades_only_the_old_default_pair_and_respects_explicit_limits() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    for (tokens, ms) in [(512, 20_000), (512, 30_000), (8000, 20_000), (0, 0)] {
        let raw = format!("[[providers]]\nmax_tokens = {tokens}\ntimeout_ms = {ms}\n");
        fs::write(&path, &raw).unwrap();
        let mut config = AppConfig::load_from(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        let provider = &mut config.providers[0];
        let expected = if (tokens, ms) == (512, 20_000) { (8192, 120_000) } else { (tokens, ms) };
        assert_eq!((provider.max_tokens, provider.timeout_ms), expected);
        provider.max_tokens = tokens;
        provider.timeout_ms = ms;
        config.save_to(&path).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap(), config);
    }
}

#[test]
fn named_identity_survives_rename_and_uses_current_style() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    let mut config = AppConfig::default();
    let role = RelationshipRole::Named("first".into());
    config.default_role = role.clone();
    config.identities.push(Identity {
        id: "first".into(), name: "导师".into(), style: "简短".into(),
    });
    config.save_to(&path).unwrap();
    let mut config = AppConfig::load_from(&path).unwrap();
    config.identities[0].name = "项目导师".into();
    config.identities[0].style = "先肯定，再建议".into();
    assert_eq!(config.prompt_role(&role),
        RelationshipRole::Custom("身份：项目导师\n回复风格：先肯定，再建议".into()));
    config.identities.clear();
    assert!(!config.has_role(&role));
    assert_eq!(config.prompt_role(&role), RelationshipRole::Auto);
}

#[test]
fn reply_style_defaults_and_overrides_round_trip() {
    let mut config: AppConfig = toml::from_str(r#"
        [styles]
        general = "不说客套话"
        omit_period = false
        [styles.roles.Leader]
        text = "直接说结论"
        omit_period = true
        [styles.roles.Client]
        text = "礼貌"
    "#).unwrap();
    assert_eq!(config.styles.general, "不说客套话");
    assert_eq!(config.styles.roles["Leader"].text, "直接说结论");
    assert_eq!(config.styles.roles["Client"].text, "礼貌");
    config.validate().unwrap();
    let raw = toml::to_string(&config).unwrap();
    assert!(!raw.contains("omit_period"));
    assert_eq!(toml::from_str::<AppConfig>(&raw).unwrap(), config);
    assert!(toml::from_str::<AppConfig>("[styles]\nomit_period='no'").is_err());
    assert!(toml::from_str::<AppConfig>("[styles.roles.Leader]\nunknown=true").is_err());
    config.styles.general = "长".repeat(2001);
    assert!(matches!(config.validate(), Err(ConfigError::InvalidStyle)));
}

#[test]
fn legacy_image_setting_is_ignored_and_not_written_back() {
    let config: AppConfig = toml::from_str(
        "[[providers]]\nid='local-ollama'\nsupports_vision=true"
    ).unwrap();
    config.validate().unwrap();
    assert!(!toml::to_string(&config).unwrap().contains("supports_vision"));
}
