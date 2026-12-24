# ReTalk 使用与开发指南

[返回项目首页](../README.md) · [下载与更新](https://github.com/cutelulu5/retalk/releases/latest)

本指南介绍 Linux 安装、模型配置、常见问题和开发步骤。Windows 后端仍在开发中，当前发布包面向 Linux X11。

## Linux 安装与卸载

发布的 Linux 包面向使用 X11 的 Debian 系桌面，支持 amd64 和 arm64。可用 `dpkg --print-architecture` 查看架构，`echo "$XDG_SESSION_TYPE"` 查看会话类型。原生 Wayland 暂未支持。若在升级，请先从浮窗「··· → 退出 ReTalk」关闭旧进程。

将对应架构的 `.deb` 和 `.deb.sha256` 放在同一目录，进入该目录后校验并安装。

```sh
deb="retalk_0.1.2-1_$(dpkg --print-architecture).deb"
sha256sum -c "$deb.sha256" && sudo apt install "./$deb"
```

应用菜单里的中文名称为「ReTalk 职场话术助手」。首次启动会引导设置，保存后常驻等待热键。程序常驻时，再次点击同一图标即可打开设置。也可右键选择「打开 API 与设置」，或运行 `retalk --settings`。如果设置窗口已经打开，会唤回原窗口，保留正在编辑的内容。

Linux 常驻进程通过 `$XDG_RUNTIME_DIR/retalk.sock` 接收同一用户的设置请求，运行时目录不可用时使用 `/tmp/retalk-<uid>.sock`。重复启动的进程发送 `settings` 后退出。异常退出后，下次启动会在确认连接被拒绝后清理本用户的残留套接字。

安装后从应用菜单重新启动。用 `dpkg-query -W retalk` 核对包版本，用 `/usr/bin/retalk --check` 检查安装的程序。两者都只反映磁盘上的版本，已经启动的旧进程需要先退出。

「模型服务」里选择预设会填入服务名称、地址和模型。切换云服务后请核对已有密钥，选择本机 Ollama 会清空密钥输入框。模型名可以按实际可用列表修改。「通用设置」管理快捷键、角色、脱敏、排除应用和登录自启。

勾选「登录时自动启动 ReTalk」并保存，会在 `$XDG_CONFIG_HOME/autostart/retalk.desktop`（默认 `~/.config/autostart/retalk.desktop`）创建用户自启项。卸载前可取消勾选并保存，再运行下列命令。卸载不会删除用户配置和凭据。

```sh
sudo apt remove retalk
```

## 从源码构建安装包

在仓库根目录使用当前 stable 版 Rust 和 Cargo。Linux 需要 C 编译器、链接器、binutils、dpkg-deb、xz 和 sha256sum。打包脚本使用锁文件和离线模式，首次打包前先下载依赖。

```sh
sudo apt install build-essential binutils dpkg-dev xz-utils
cargo fetch --locked
bash packaging/linux/build-deb.sh
```

默认打包本机架构。要在 amd64 的 Debian 系主机上交叉编译 ARM64，可安装以下工具。若使用 rustup 管理 Rust，请添加对应目标。

```sh
sudo apt install gcc-aarch64-linux-gnu libc6-dev-arm64-cross binutils-aarch64-linux-gnu
rustup target add aarch64-unknown-linux-gnu
bash packaging/linux/build-deb.sh arm64
```

安装包和 SHA-256 文件写入 `dist/`。脚本核对 ELF 架构，从版本化符号推导 libc6 依赖。v0.1.2 的两个发布包要求 glibc 2.30 或更高版本。本机构建的要求取决于所用工具链和系统库，可用 `dpkg-deb -f 文件名.deb Depends` 查看。

## 运行和测试

```sh
cargo fetch --locked
cargo test --workspace --locked
cargo run -p retalk-app -- --check
cargo run -p retalk-app -- --settings
cargo run -p retalk-app
cargo doc --workspace --no-deps
```

`--check` 检查平台、离线 OCR、配置路径及模型凭据，显示生效的输出上限和超时，不截图、不请求模型，也不唤起设置。`--settings` 默认单独打开设置，保存后退出。在 Linux 上已有常驻进程时，设置由该进程打开，关闭窗口后继续监听热键。

本地免认证服务可以留空 API Key。直接粘贴密钥后，「测试连接」和「拉取模型列表」只在内存中使用密钥。点击「保存配置」时，ReTalk 优先写入系统凭据库并读回核对。凭据库缺失、未解锁、超时或读回值不一致时，会自动保存到本机私有凭据文件，无需重新输入。

## 在聊天窗口使用

把光标放在输入框内，按 `Alt+R`。空输入框会根据联系人和可见聊天记录预测回复。有草稿时，ReTalk 会拼接光标前后的原文进行润色，保留换行，不按可见行数或字数裁剪。即使本地 OCR 不可用，也可以单独润色已读到的草稿。

点击浮窗的角色可切换语气。识别到联系人时，会记住手动选择的角色。没有可靠名称时，标题只显示模式，本次选择不会写入角色记录。点击「换一版」或按 `Ctrl+R` 复用当前上下文。生成完成后点击「填入回复」「替换原文」或按 `Tab` 写入，不自动发送。点击「取消」或按 `Esc` 放弃预览。润色期间手动修改过草稿时，请重新按 `Alt+R`。浮窗右上角的「···」菜单可打开设置或退出。

[润色预览](images/revision.png) · [预测回复](images/reply.png) · [模型服务](images/config.png) · [通用设置](images/system.png)

测试不需要真实模型、密钥或桌面会话。HTTP 集成测试优先在 `127.0.0.1` 监听临时端口，若系统拒绝监听，则通过进程内双向流测试 HTTP/1.1 和 SSE。首次下载依赖后，可加 `--locked --offline` 运行。

## 常见问题

| 遇到的情况 | 建议检查 |
| --- | --- |
| 安装新版本后界面没有变 | 从旧浮窗「··· → 退出 ReTalk」，再从应用菜单启动。核对 `command -v retalk` 是否指向预期的程序。 |
| 按下快捷键没有反应 | 运行 `retalk --check` 查看平台和配置。确认处于可用的 X11 会话、程序正在运行、当前应用未被排除，触发键没有被其他应用占用。 |
| 能润色，空框预测失败 | 运行 `tesseract --list-langs`，检查中文和英文语言包。让最近的消息可见，确认「模型服务」的地址、模型名和凭据有效。 |
| 显示「无法核对原草稿」 | 重新点进原输入框，取消选区，按 `Alt+R`。部分自绘输入框没有无障碍接口，也不支持标准选区快捷键。无法确认原文时，ReTalk 会停止替换。 |
| 预览标题没有联系人 | 识别不到姓名，或顶部仅有时间、按钮和疑似图标的字符时，会隐藏联系人。此时仍然可以预览和换角色。 |
| 回复被截断或超时 | 可在「生成偏好」把相应限制设为 `0`。同时检查模型服务自身的上下文、单次输出和网关超时设置。 |

提交[问题反馈](https://github.com/cutelulu5/retalk/issues)时，请说明系统、桌面会话、架构、ReTalk 版本和复现步骤。请隐去联系人、聊天原文、配置路径和密钥。

## 离线 OCR

默认构建使用本地 Tesseract。若安装时跳过了推荐依赖，请补齐 Tesseract、简体中文和英文语言包。下方最后一条命令需要在源码目录运行，它在内存中绘制 HELLO，校验识别结果和坐标，不读取桌面。

```sh
sudo apt install tesseract-ocr tesseract-ocr-chi-sim tesseract-ocr-eng at-spi2-core
tesseract --list-langs
cargo run -p retalk-core --example ocr_probe
```

- `LocalOcrManager::detect` 检查模型目录和 Tesseract 语言包。`diagnostics()` 提供缺少的文件、运行时和语言信息。截图经内存管道送入 Tesseract，返回带坐标的 TSV。管理器取得图像所有权，在处理结束或取消时清空所持像素缓冲区。
- 模型目录依次取 `RETALK_OCR_MODEL_DIR`、程序旁的 `assets/models`、工作目录的 `assets/models`、用户本地数据目录的 `retalk/models`。每个目录检查 `det.onnx`、`rec.onnx`、`ppocr_keys_v1.txt`。接入实际推理库时，实现 `OcrEngine` 与 `OnnxOcrEngine::load`，调用 `LocalOcrManager::detect_with_onnx::<E>(&dirs)`。当前没有内置 ONNX 运行时或模型。
- 原始分辨率识别用 `recognize(image)`。桌面端使用 `recognize_at_scale(image, win.scale_factor)`，在 100% 缩放下将不超过约 207 万像素的截图放大 1.5 倍供中文 Tesseract 识别，高分屏按逻辑尺寸识别。两者均返回相对原截图的物理像素。`parse_layout` 需要原图宽高。用 `win.to_screen(ctx.input_anchor)` 转为桌面逻辑坐标，支持负屏幕原点。

## 配置

Linux 使用 `$XDG_CONFIG_HOME/retalk/config.toml`，未设置时为 `~/.config/retalk/config.toml`。Windows 使用 `%APPDATA%\retalk\config.toml`。缺少文件时默认使用本机 Ollama 配置，不主动发起请求。`AppConfig::save` 校验后以同目录临时文件原子替换正式文件。

下面是环境变量引用的示例。使用时换成实际服务地址、模型名和环境变量名。

```toml
config_version = 1
active_provider_id = "work"
default_role = "Auto"

[[providers]]
id = "work"
name = "工作模型"
base_url = "https://example.org/v1"
api_key_ref = "env://RETALK_WORK_KEY"
model = "work-model"
temperature = 0.6
max_tokens = 8192
timeout_ms = 120000
stream = true
supports_vision = false

[hotkeys]
trigger = "Alt+R"
accept = "Tab"
cancel = "Esc"
regenerate = "Ctrl+R"

[privacy]
pii_masking = true
blocked_processes = ["1Password", "KeePass", "KeePassXC", "ssh"]
```

在「模型服务 → 生成偏好」中点击数值可直接输入。默认输出上限为 8192 tokens，设为 `0` 后省略请求中的输出上限参数。默认请求超时为 120 秒，设为 `0` 后取消客户端的总超时，仍可手动取消生成。服务商的上下文、输出和网关限制依然有效。客户端保留网络响应和剪贴板的内存保护。

旧版无版本号的配置如果同时使用 `512` tokens 和 `20000` 毫秒，加载时自动采用新版默认值。其他组合保持原值。仅在用户保存时更新配置文件。官方 DeepSeek 的 `deepseek-flash` 请求关闭思考模式，优先返回回复正文。

`config.toml` 中的 `api_key_ref` 只保存引用，接受空字符串（免认证）、`env://变量名`、`keyring://retalk/账户名` 或 `local://retalk/账户名`。请勿将明文密钥写入配置或自定义请求头。

界面直接保存密钥时使用服务商 ID 作为账户名。例如，ID 为 `work` 时，系统凭据库验证成功后保存 `keyring://retalk/work`，自动回退时保存 `local://retalk/work`。本机密钥以明文单独保存在配置目录的 `secrets.toml`，Linux 默认为 `~/.config/retalk/secrets.toml`，Windows 为 `%APPDATA%\retalk\secrets.toml`。Unix 下新建目录权限为 `0700`，文件以 `0600` 权限原子替换。请勿分享或提交该文件。若不希望密钥写入本机文件，可直接填写环境变量或已配置的系统凭据库引用。

手动配置 `keyring://retalk/work` 时，服务名为 `retalk`，账户名为 `work`。以下命令会交互式询问密钥，不要把密钥写进命令行。

| 系统 | 凭据写入命令 |
| --- | --- |
| Linux，使用 libsecret | `secret-tool store --label=ReTalk service retalk username work` |
| Linux，未安装 secret-tool 时 | `keyring -b keyring.backends.SecretService.Keyring set retalk work` |
| Windows，使用 keyring 命令 | `keyring -b keyring.backends.Windows.WinVaultKeyring set retalk work` |

读取已有引用时只访问指定的凭据来源。若密钥不可用，请在设置中重新粘贴密钥并保存，或改用有效引用。

角色记录用 `RoleMemory::remember` 修改并调用 `save`，写入配置目录下的 `roles.json`。键由软件名和联系人名的长度分隔编码计算 SHA-256。角色值（包括自定义风格）以明文保存，选择 `Auto` 会移除该联系人的手动记录。

## 接入桌面端

ReTalk 使用 Rust 2021 工作区。[核心引擎](../crates/retalk-core)、[平台后端](../crates/retalk-platform)和[桌面应用](../crates/retalk-app)分别负责模型与上下文、原生输入和界面交互。架构设计见 [DESIGN.md](../DESIGN.md)。

`create_backend()` 创建原生后端。用 `HotkeySpec::parse(&config.hotkeys.trigger)` 解析触发键后，调用 `start_event_loop` 接收 `PlatformEvent`。显示预览时启用 `set_preview_key_grab(true)`，退出预览的所有路径都应调用 `set_preview_key_grab(false)`。用 `get_monitor_work_area` 获取工作区后，将逻辑坐标交给 `compute_overlay_position`。无桌面测试可使用 `MockPlatformBackend`。

Linux 需要可访问的 X11 会话、支持 `_NET_ACTIVE_WINDOW` 的窗口管理器和用于模拟输入的 XTEST 扩展，无需 root 或 evdev 权限。安装 `at-spi2-core` 后，支持无障碍接口的控件可直接提供文本、边界和光标位置。X11 后端应保持存活，以便继续响应恢复后剪贴板的读取请求。

1. 在读取输入和截图前检查 `PrivacyConfig::is_blocked`。Linux 优先通过 AT-SPI 读取焦点编辑器的光标前后两段。无原生接口时和 Win32 上，备份剪贴板，用 `Ctrl+Shift+Home` 和 `Ctrl+Shift+End` 分别选择、复制两段，然后恢复剪贴板。自绘控件需支持这些标准按键。替换前核对窗口、可用的编辑器标识和实际选区内容，直接粘贴覆盖匹配的选区。
2. IM 截图优先按输入框边界、面板分隔线遮掉输入区和可定位的会话列表，再用本地 OCR 提取联系人和历史消息。没有定位线索时以窗口高度的 75% 估算输入区上沿。邮件按邮件头和引用分隔符提取往来内容。特殊布局可能影响上下文识别。OCR 结果不参与生成模式选择或草稿校验。
3. 联系人名称从聊天区标题或邮件头提取。窗口标题只用于窗口核对和场景判断，不作为联系人。手动记忆优先于备注推断。开启脱敏后，所有用户字段共享一个请求内的 `PiiMasker`。匹配范围包括中国大陆手机、邮箱、居民身份证、常见银行卡号、IP 地址和带货币标识的金额。格式异常或识别错误可能漏检。
4. `OpenAiClient::test_connection` 和 `list_models` 使用模型列表接口。`stream_chat_completion` 通过回调输出过滤后的增量。Esc 调用 `CancellationToken::cancel`。仅对成功返回的完整字符串调用 `unmask`，再允许用户接受。取消、截断或请求失败时丢弃预览，保留原稿。

[核心库示例](../crates/retalk-core/src/lib.rs) 展示了角色选择、脱敏和流式回调。[跨模块测试](../crates/retalk-core/tests/workflow.rs) 覆盖中文词框重叠、滚动草稿及跨分片占位符还原。
