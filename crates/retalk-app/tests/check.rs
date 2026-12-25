use retalk_core::config::AppConfig;
use std::process::Command;

#[test]
fn headless_self_check_distinguishes_missing_and_configured_models_without_printing_keys() {
    let profile = tempfile::tempdir().unwrap();
    let path = profile.path().join("retalk").join("config.toml");
    let run = || {
        let output = Command::new(env!("CARGO_BIN_EXE_retalk-app"))
            .arg("--check")
            .env("XDG_CONFIG_HOME", profile.path())
            .env("APPDATA", profile.path())
            .env("RETALK_OCR_OFFLINE", "1")
            .env_remove("DISPLAY")
            .env("RETALK_SELF_CHECK_KEY", "sk-self-check-private")
            .output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        let output = String::from_utf8(output.stdout).unwrap();
        assert!(output.contains("平台后端") && output.contains("本地 OCR"));
        assert!(output.contains(&*path.to_string_lossy()));
        assert!(!output.contains("sk-self-check-private"));
        output
    };
    assert!(run().contains("尚未配置"));
    assert!(!path.exists());
    let mut config = AppConfig::default();
    config.providers[0].api_key_ref = "env://RETALK_SELF_CHECK_KEY".into();
    config.save_to(&path).unwrap();
    let configured = run();
    assert!(configured.contains("模型配置就绪"));
    assert!(configured.contains("8192 tokens") && configured.contains("120000 毫秒"));
    config.providers[0].max_tokens = 0;
    config.providers[0].timeout_ms = 0;
    config.save_to(&path).unwrap();
    let automatic = run();
    assert!(automatic.contains("由模型决定") && automatic.contains("请求超时 · 不限"));
    config.providers[0].model.clear();
    config.save_to(&path).unwrap();
    assert!(run().contains("模型配置未就绪"));
}
