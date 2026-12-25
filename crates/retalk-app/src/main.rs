#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(unix)]
mod instance;
#[cfg(windows)]
#[path = "windows_instance.rs"]
mod instance;
mod ui;

use retalk_app::{coordinator::Coordinator, preferences::check_model};
use retalk_core::{config::{AppConfig, RoleMemory}, ocr::{model_directory, LocalOcrManager}};
use retalk_platform::{create_backend, PlatformResult};
use std::{env, process::ExitCode};
use tokio::sync::watch;
use ui::{overlay::Next, settings::Notice};

#[derive(Clone, Copy, PartialEq, Eq)]
enum DesktopRequest {
    Settings,
    Quit,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            #[cfg(windows)]
            instance::report_error(&err.to_string());
            eprintln!("ReTalk · {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> PlatformResult<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    #[cfg(windows)]
    if args.iter().any(|arg| matches!(arg.as_str(), "--check" | "--help" | "-h")) {
        instance::console();
    }
    let settings_only = match args.as_slice() {
        [] => false,
        [arg] if arg == "--check" => {
            check().await;
            return Ok(());
        }
        [arg] if arg == "--settings" => true,
        [arg] if arg == "--help" || arg == "-h" => {
            println!("retalk-app [--check | --settings]\n默认后台等待热键。--check 自检，--settings 编辑配置。");
            return Ok(());
        }
        _ => return Err("用法为 retalk-app [--check | --settings]".into()),
    };

    // Forward before loading credentials or trying to grab a second hotkey.
    let (_settings_tx, mut requests) = watch::channel(crate::DesktopRequest::Settings);
    #[cfg(any(unix, windows))]
    let Some(_instance) = instance::Instance::start(_settings_tx)? else {
        return Ok(());
    };

    let path = AppConfig::path()?;
    let (mut config, notice) = match AppConfig::load_from(&path) {
        Ok(cfg) => {
            let notice = if !path.is_file() {
                Some(Notice::FirstRun)
            } else {
                check_model(&cfg).await.err().map(|err| Notice::Error(err.to_string()))
            };
            (cfg, notice)
        }
        Err(err) => (AppConfig::default(), Some(Notice::Error(format!("{err}。保存将替换原配置。")))),
    };
    if settings_only || notice.is_some() {
        let Some(saved) = ui::settings::show(config, notice, &mut requests)? else { return Ok(()) };
        if settings_only { return Ok(()); }
        config = saved;
    }

    while *requests.borrow() != DesktopRequest::Quit {
        let backend = create_backend()?;
        let ocr = LocalOcrManager::for_desktop().await;
        let coordinator = match Coordinator::start(backend.into(), ocr, config.clone(), RoleMemory::path()?) {
            Ok(coordinator) => coordinator,
            Err(e) => {
                let message = format!("无法开始监听 {}，{e}。请调整设置后重试。", config.hotkeys.trigger);
                let Some(saved) = ui::settings::show(config, Some(Notice::Error(message)), &mut requests)?
                    else { return Ok(()) };
                config = saved;
                continue;
            }
        };
        let next = desktop(&coordinator, &mut requests).await;
        coordinator.shutdown().await;
        match next? {
            Next::Settings => {
                // Release the old backend's hotkey before opening settings.
                // Re-register even if the user just closed the form.
                if let Some(saved) = ui::settings::show(config.clone(), None, &mut requests)? {
                    config = saved;
                }
            }
            _ => return Ok(()),
        }
    }
    Ok(())
}

async fn desktop(coordinator: &Coordinator, requests: &mut watch::Receiver<crate::DesktopRequest>) -> PlatformResult<Next> {
    let mut view = coordinator.subscribe();
    loop {
        let position = tokio::select! {
            biased;
            opened = requests.changed() => {
                opened.map_err(|_| "设置请求监听已停止")?;
                return Ok(match *requests.borrow_and_update() {
                    DesktopRequest::Settings => Next::Settings,
                    DesktopRequest::Quit => Next::Quit,
                });
            }
            state = view.wait_for(|ui| ui.visible()) => {
                state.map_err(|_| "平台事件监听已停止")?.position
            }
        };
        match ui::overlay::show(coordinator, position, requests.clone())? {
            Next::Wait => {}
            other => return Ok(other),
        }
    }
}

/// Self-check does not register shortcuts, touch the clipboard, capture any
/// window, connect to the model service or initialize a graphics context.
async fn check() {
    println!("ReTalk {} · {}", env!("CARGO_PKG_VERSION"), env::consts::OS);
    match create_backend() {
        Ok(_) => println!("平台后端可用 · {}", if cfg!(windows) { "Win32" } else { "X11" }),
        Err(e) => println!("平台后端不可用 · {e}"),
    }
    if let Ok(dir) = model_directory() {
        println!("共享 OCR 模型目录 · {}", dir.display());
    }
    match LocalOcrManager::detect().await {
        Ok(ocr) => println!("本地 OCR 可用 · {}", ocr.backend_name()),
        Err(e) => println!("本地 OCR 不可用 · {e}"),
    }
    let path = match AppConfig::path() {
        Ok(path) => path,
        Err(err) => {
            println!("配置路径不可用 · {err}\n模型配置无法读取");
            return;
        }
    };
    println!("配置文件 · {}", path.display());
    if !path.is_file() {
        println!("模型尚未配置，首次启动将打开设置");
        return;
    }
    match AppConfig::load_from(path) {
        Err(e) => println!("模型配置无效 · {e}"),
        Ok(config) => match check_model(&config).await {
            Err(e) => println!("模型配置未就绪 · {e}"),
            Ok(()) => {
                if let Ok(p) = config.active_provider() {
                    let auth = if p.api_key_ref.is_empty() { "免认证" } else { "密钥可用" };
                    println!("模型配置就绪 · {} / {} · {auth} · {}", p.name, p.model, config.hotkeys.trigger);
                    let tokens = if p.max_tokens == 0 { "由模型决定".into() } else { format!("{} tokens", p.max_tokens) };
                    let timeout = if p.timeout_ms == 0 { "不限".into() } else { format!("{} 毫秒", p.timeout_ms) };
                    println!("输出上限 · {tokens} · 请求超时 · {timeout}");
                }
            }
        },
    }
}
