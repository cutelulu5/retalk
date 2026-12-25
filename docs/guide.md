# ReTalk 0.2.0 使用指南

[项目首页](../README.md) · [已发布版本](https://github.com/cutelulu5/retalk/releases) · [从源码构建](#从源码构建) · [数据与凭据](#数据与凭据)

## Windows 10 / 11 x64

安装版和免安装版包含同样的程序、ONNX Runtime 和中文 OCR 模型。两者使用同一个当前用户配置目录。**免安装版也会在用户目录保存设置**。安装包没有代码签名，请从可信来源取得。核对随包提供的 SHA-256 文件后再运行。

1. 下载 Windows x64 安装包和同名 `.sha256` 文件。在该目录打开 PowerShell，按实际文件名修改下方的 `$file` 并执行校验。免安装版的文件名为 `ReTalk-0.2.0-windows-x64.zip`。
2. 安装版默认安装到 `%LOCALAPPDATA%\Programs\ReTalk`，只在当前用户的开始菜单创建一个「ReTalk」入口。升级时先右击任务栏通知区域的 ReTalk 图标并退出，再直接运行新版安装包。安装器会清理旧版创建的多余快捷方式，保留配置和联系人数据。免安装版请完整解压，保留两个 DLL、`ocr-models` 和其他文件，再双击 `ReTalk.exe`。
3. 首次启动配置模型，保存后在任务栏通知区域常驻。再次打开「ReTalk」或左击托盘图标即可进入设置。

```powershell
$file = 'ReTalk-0.2.0-windows-x64-setup.exe'
$expected = ((Get-Content -LiteralPath "$file.sha256" -Raw) -split '\s+')[0]
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $expected) {
    throw "文件校验失败，请重新获取安装包"
}
"SHA-256 校验通过"
```

需要自检时，按 **Win+R** 并运行 `%LOCALAPPDATA%\Programs\ReTalk\check.cmd`。免安装版可直接双击解压目录中的 `check.cmd`。若提示运行库加载失败，先检查是否完整解压，必要时安装 [Microsoft Visual C++ x64 运行库](https://aka.ms/vs/17/release/vc_redist.x64.exe)。聊天软件和 ReTalk 建议都以普通用户权限启动。

勾选「登录时自动启动 ReTalk」并保存后，当前程序路径写入 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `ReTalk` 值。移动免安装目录前请先关闭自启。安装版可在系统「已安装的应用」中卸载，移除程序、快捷方式和指向本安装目录的自启项。配置、凭据和联系人数据保留。免安装版退出后可移除解压目录。

## Linux X11

适用于 Debian 系发行版的 amd64 和 arm64。执行 `echo "$XDG_SESSION_TYPE"` 确认 X11 会话，原生 Wayland 暂未支持。将对应架构的 `.deb` 和 `.deb.sha256` 放到同一目录。升级前从浮窗右上角「··· → 退出 ReTalk」结束旧进程。

```sh
deb="retalk_0.2.0-1_$(dpkg --print-architecture).deb"
sha256sum -c "$deb.sha256" && sudo apt install "./$deb"
retalk --check
```

从应用菜单启动「ReTalk 职场话术助手」。再次点击同一图标可修改设置。若界面中文字显示为方框，请安装 `fonts-noto-cjk`。建议安装 `at-spi2-core` 和 `libsecret-tools`，以便使用无障碍接口读取草稿和系统凭据库。

自启文件为 `$XDG_CONFIG_HOME/autostart/retalk.desktop`，默认在 `~/.config/autostart/`。卸载前请取消「登录时自动启动 ReTalk」并保存，然后退出程序、运行 `sudo apt remove retalk`。卸载会保留用户配置和凭据。

## 第一次使用

1. 在「模型服务」里选服务，核对地址、模型名称和 API Key。本机 Ollama 默认访问 `http://127.0.0.1:11434/v1`，示例模型为 `qwen2.5:14b`。先启动 Ollama 并准备模型，或手动改为已经安装的模型。安装包只包含 OCR 所需的模型，生成回复的语言模型由你选择的服务提供。
2. 点击「测试连接」或「拉取模型列表」。两者查询模型列表接口，有些兼容服务仅提供生成接口，可以直接填写模型名。选择预设会更新名称、地址和模型。切换服务协议、主机或端口时会清空旧密钥和自定义请求头，请为新服务填写凭据。
3. 点击「保存配置」。将光标放在聊天输入框，确认最近的对话可见，再按 **Alt+R**。为空时根据上下文拟回复，有文字时润色整个草稿，包括光标前后的文字和换行。
4. **Ctrl+R** 用相同上下文换一版，**Esc** 取消。确认内容后按 **Tab** 或点「填入回复」「替换原文」。ReTalk 不按发送键。核对联系人、时间、数量和承诺后自行发送。

预览期间可以切换角色、拖动浮窗边缘或右下角调整大小。若换了会话、改过草稿或收到了需要考虑的新消息，请取消后重新触发。部分聊天软件在同一个窗口和输入框内切换会话，系统未必能区分。

登录后正常启动会常驻。`--settings` 单独启动时只编辑配置，保存后退出。已有实例时，新启动的请求交给原进程，关闭设置后恢复常驻。`--check` 检查后端、OCR、配置和凭据是否可读，不截图、不测试模型连接。OCR 文件缺失时，除非关闭自动下载，自检也会尝试准备模型。

## 回复偏好与联系人

**身份与语气**。在「通用设置」选择默认角色。选「自动」时根据联系人备注推断关系。预览里手动选择的角色优先，切回「自动」会清除该联系人的手动选择。无法确定联系人时，只改变本次预览。

在「回复偏好」选择「通用偏好」或具体身份，分别填写表达习惯。新建身份需要名称和风格，新身份会设为默认，最后点「保存配置」生效。改名会保留已有的联系人关联。删除身份后，关联的联系人会改用当前默认角色。切换编辑范围只影响正在编辑的偏好。

**本机私聊风格学习默认关闭**。需要时到「联系人」开启并保存，之后在支持的私聊里按触发键。账号分组由你填写，建议为工作号和个人号分别设置分组。识别依据是当前分组、应用和备注名。同一应用和分组中的同名联系人请设置不同备注。程序无法从截图获取稳定的聊天账号 ID。

- 微信、企业微信、QQ、TIM、飞书、Lark、钉钉等按应用名和布局判断私聊。群聊特征明显、标题不清、看不到消息或识别失败时跳过。邮件不使用联系人画像。
- 每次新触发最多检查最近 32 条识别到的消息。双方分开统计，每侧最多保留 64 条不同消息的标记和特征。单侧达到至少 3 条不同消息、分布在至少 2 轮有效采样后才生成该侧风格摘要。换一版不会重复学习。
- 用「刷新」查看分组下的联系人，按备注或应用名搜索。展开联系人后可以选「自动学习」「只用手写偏好」「停用此人画像」。修改后请点**保存此人画像**。这里的变更直接写入数据库，与页面右下角的「保存配置」分开。
- 「清除学习结果」保留已保存的偏好。「删除画像」移除该行，学习开启时下次在相同私聊触发可重新创建。若希望长期跳过某人，可停用此人画像。关闭全局学习后，生成不再查询或更新画像，已经保存的数据仍可管理。

本次明确写下的意思优先。语气冲突时，依次参考联系人手写偏好、你对该联系人的表达习惯、身份偏好和通用偏好。对方的习惯只帮助理解语气。生成结果仍需核对。

[模型服务](images/config.png) · [回复偏好](images/styles.png) · [联系人](images/contacts.png) · [通用设置](images/system.png)

## 生成参数

| 设置 | 默认值 | 含义 |
| --- | --- | --- |
| 输入上限 | 0 字 | 统计草稿和可见对话的字符总数。超过上限会提示修改，避免截断原意。0 表示不限 |
| 输出上限 | 8192 tokens | 0 表示省略输出上限参数 |
| 请求超时 | 120 秒 | 0 表示取消客户端总超时，仍可按 Esc 取消 |
| 生成温度 | 0.5 | 调节措辞变化幅度 |
| 流式输出 | 开 | 逐步显示回复，生成成功后才能填入 |

模型服务自身的限制仍然生效。**深度思考**的「检测支持」会用固定算术题对比开关状态，最多请求 6 次，可能消耗额度。检测不使用聊天、草稿和联系人数据。验证成功后再调整开关并保存。更换模型或地址后需重新检测。

触发键可用字母、数字、Space、F1 至 F12，配合 Ctrl、Alt、Shift、Win 或 Super 组合。Win 和 Super 表示同一修饰键。建议避开系统保留键和常用编辑快捷键。

## 数据与凭据

Windows 使用 `%APPDATA%\retalk\`。Linux 使用 `$XDG_CONFIG_HOME/retalk/`，默认是 `~/.config/retalk/`。升级前可以退出程序并备份整个目录，请勿把备份放入公开仓库。

| 文件 | 保存的内容 |
| --- | --- |
| `config.toml` | 模型连接、密钥引用、输入上限、角色、身份、风格、分组及隐私设置 |
| `roles.json` | 应用与联系人组合的散列索引、你选择的角色或身份标识。散列并非加密 |
| `reply-contacts.sqlite3` | 本地 SQLite 联系人库，保存账号分组、应用、备注、手写偏好、风格特征和去重标记。数据库未加密，不保存截图或自动采集的消息原文 |
| `secrets.toml` | 系统凭据库不可用时可能生成的本机明文密钥文件 |

ReTalk 随程序提供 SQLite，无需安装数据库服务。管理联系人不需要联网。联系人画像、角色记忆、系统凭据分别保存，删除某个画像不会同时删除该联系人的手动角色。要重置全部画像，请先退出 ReTalk，备份后移走 `reply-contacts.sqlite3` 及其同名前缀的日志文件。

直接粘贴 API Key 时，测试连接、拉取列表和检测思考使用内存中的值。点击「保存配置」时优先写入凭据库并读回核对。Windows 使用凭据管理器的 `ReTalk/<服务 ID>` 项，Linux 优先通过 `secret-tool` 访问 Secret Service。写入失败或无法读回时会回退到 `secrets.toml`。若不希望落盘，请在 API Key 栏填 `env://RETALK_MODEL_KEY` 并确保启动程序的环境中已有该变量。切换引用不会主动删除历史凭据。

**请求范围**。热键触发后，截图在内存中识别，提交给生成服务的内容是文字，包括可见消息、识别出的联系人、草稿、相关身份和风格信息。开启画像时，还可能包含本人的手写偏好和双方的风格摘要。要让这些文字留在本机，请选用实际在本机处理请求的服务。

「敏感信息脱敏」默认关闭。开启后，发送前尝试遮盖常见手机号、邮箱、身份证号、银行卡号、IP 和带货币标识的金额，完整结果返回后还原。脱敏可能漏识别姓名、编号、非常规格式等内容。请在「通用设置 → 排除应用」填入敏感软件的进程名，以逗号或换行分开。排除检查发生在读取草稿和截图之前。

部分输入框需要借助选区、复制和粘贴操作，ReTalk 会尝试恢复剪贴板。系统剪贴板历史和第三方剪贴板管理器可能保留中间内容。触发时请松开快捷键，避免同时操作剪贴板，勿在密码或其他敏感输入框中使用。

## 配置示例

一般只需使用设置界面。要手工编辑，请先退出程序。下面的 TOML 使用本机服务、关闭画像、保留默认热键。

```toml
config_version = 1
active_provider_id = "local-ollama"
default_role = "Auto"
input_chars = 0

[[providers]]
id = "local-ollama"
name = "本机 Ollama"
base_url = "http://127.0.0.1:11434/v1"
api_key_ref = ""
model = "qwen2.5:14b"
temperature = 0.5
max_tokens = 8192
timeout_ms = 120000
stream = true

[hotkeys]
trigger = "Alt+R"

[profiles]
enabled = false
account = "默认"

[styles]
general = "简短自然，先回答问题。"

[styles.roles.Colleague]
text = "直接说下一步，避免套话。"

[privacy]
pii_masking = false
blocked_processes = ["1Password", "KeePass", "KeePassXC", "ssh"]
```

`api_key_ref` 可用空字符串、`env://变量名`、`keyring://retalk/账户名` 或 `local://retalk/账户名`。不要把明文密钥写进配置和自定义请求头。无版本号的旧配置若同时使用 512 tokens 和 20000 毫秒，加载时会采用新版默认值。其他组合保留，只有保存时才更新配置文件。

## 本地 OCR

本版使用 [PP-OCRv6 Small](../assets/ppocrv6-small/README.md) 和 ONNX Runtime CPU。在程序旁 `ocr-models/ppocrv6-small/` 或 Linux 的 `/usr/share/retalk/ocr-models/ppocrv6-small/` 放入完整、校验通过的 `det.onnx`、`rec.onnx` 和 `keys.txt`，程序可直接读取。

如果随包文件缺失或损坏，程序会查找当前用户缓存。Windows 为 `%LOCALAPPDATA%\ocr-models\ppocrv6-small\`，Linux 为 `$XDG_DATA_HOME/ocr-models/ppocrv6-small/`，默认在 `~/.local/share/ocr-models/ppocrv6-small/`。缺少文件时会尝试从固定版本的公开模型仓库下载并核对 SHA-256。

**完全离线使用**时，请提前准备 OCR 文件和本机语言模型。启动前设置 `RETALK_OCR_OFFLINE=1` 可禁止自动下载 OCR 文件，取消此限制需移除该环境变量。该开关只影响 OCR 下载，模型服务的地址仍由你配置。

## 常见问题

| 现象 | 可以先做的检查 |
| --- | --- |
| 按触发键没有反应 | 确认程序常驻、设置窗口已关闭、应用未被排除，试用其他组合键。Linux 需 X11、XTEST 和支持 `_NET_ACTIVE_WINDOW` 的窗口管理器 |
| 能润色，空框却无法预测 | 运行自检，确认本地 OCR 可用。让标题和最近的消息保持可见，避免遮挡或最小化。部分硬件加速或受保护窗口无法截图 |
| 提示输入框切换或草稿不符 | 取消选区，回到原输入框后重新触发。自绘控件可能不支持标准选区按键。Windows 还需检查双方进程的权限级别 |
| 没出现联系人或提示跳过 | 核对账号分组、聊天应用和标题。疑似群聊、姓名不明确、没有可用消息时会跳过画像。设置页可点「刷新」 |
| 请求超时或回复截断 | 调整输出上限、请求超时并检查服务侧限制。流式输出不完整时不会允许填入 |
| 旧版界面仍在运行 | 自检显示磁盘版本。先退出旧进程，再从新版本的图标启动。Windows 避免同时使用安装版和免安装版 |
| 找不到可用密钥 | 检查进程环境变量和系统凭据库是否可读。可在设置中重新填写引用。不要把真实密钥发到问题反馈中 |

[反馈问题](https://github.com/cutelulu5/retalk/issues)时，请注明系统、架构、桌面会话、版本和复现步骤。请隐去联系人、聊天、配置路径和密钥。

## 从源码构建

在仓库根目录使用当前 stable Rust、Cargo 和锁文件。Rust 工作区包含 `retalk-app`、`retalk-core`、`retalk-platform`。SQLite 随 `rusqlite` 编译，需要目标平台的 C 工具链。打包输出到 `dist/`，每个包附带独立的 `.sha256` 文件。

### Windows 原生构建

使用 x64 的 Visual Studio 开发者 PowerShell，准备 C++ 桌面工具、Windows SDK（包括 `rc.exe`）、Python 3.10+ 和 NSIS 3（`makensis.exe`）。可用 `--makensis 路径` 指定程序，或加 `--zip-only` 省略安装器。

```powershell
rustup target add x86_64-pc-windows-msvc
cargo fetch --locked
python packaging/windows/build.py --test
```

[构建脚本](../packaging/windows/build.py)默认在 Windows 选择 MSVC，在 Linux 选择 GNU。它校验官方 ONNX Runtime 1.24.2 x64 压缩包，编译图标、版本和 DPI 清单，核验三个 OCR 文件，生成 ZIP 和当前用户安装程序。首次运行需联网准备依赖和模型。`--test` 会先用同一套 DLL 和模型运行 Windows 测试程序。开发时直接运行 Cargo 生成的 `.exe`，也需将相同的 DLL 放在该程序所在目录。

- 已准备文件时，用 `--runtime 文件路径` 指向 `onnxruntime-win-x64-1.24.2.zip`，`--models-dir 目录` 指向包含三个模型文件的目录。也可设置 `RETALK_ORT_WINDOWS_ARCHIVE` 和 `RETALK_OCR_MODELS_DIR`。
- 依赖已缓存时可加 `--offline`。仅做 ZIP 时不需要 NSIS。
- Linux 交叉构建需要 x86_64 MinGW-w64 的 GCC、binutils（含 windres）、Rust 的 `x86_64-pc-windows-gnu` 目标和 NSIS。以下示例生成 Windows 文件。若已准备好 Wine，可加 `--test-runner wine` 执行 Windows 测试。

```sh
rustup target add x86_64-pc-windows-gnu
cargo fetch --locked
python3 packaging/windows/build.py --target x86_64-pc-windows-gnu
```

### Linux 源码运行和测试

需要 C/C++ 工具链、binutils、dpkg-deb、xz、sha256sum 和 X11 开发环境。首次运行还需要获取 ONNX Runtime 和 OCR 文件。

```sh
sudo apt install build-essential binutils dpkg-dev xz-utils pkg-config libx11-dev libgl1-mesa-dev
cargo fetch --locked
cargo run --locked --release -p retalk-core --example ocr_probe
cargo test --locked --workspace
cargo run --locked --release -p retalk-app -- --check
cargo run --locked --release -p retalk-app
```

`ocr_probe` 在合成图片上运行真实 CPU 推理。工作区测试使用临时配置、模拟接口和内置截图，无需真实聊天、密钥和模型服务。额外的明暗主题、小字号和缩放用例见[截图识别对比](chinese-ocr.md)。依赖和模型就绪后可用 `RETALK_OCR_OFFLINE=1 cargo test --locked --offline --workspace` 复查。

### Linux 打包

[Debian 打包脚本](../packaging/linux/build-deb.sh)以 Cargo 离线模式运行。先完成上面的依赖下载和模型准备，再在 Bash 中执行以下命令。设置 `RETALK_OCR_MODELS_DIR` 时打包经过校验的 OCR 文件。省略时安装后从用户缓存读取或首次下载。

```bash
export RETALK_OCR_MODELS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/ocr-models/ppocrv6-small"
bash packaging/linux/build-deb.sh
```

默认构建本机架构并采用 ort 提供的静态运行库。需要随包放入官方 CPU 共享库时，先准备匹配架构的 `onnxruntime-linux-x64-1.24.2.tgz` 或 `onnxruntime-linux-aarch64-1.24.2.tgz`，用 `RETALK_ORT_LINUX_ARCHIVE` 指定归档路径。脚本会核对 SHA-256、ELF 架构和动态库路径。它读取程序与运行库使用的符号，结合 `dpkg-query` 提供的包信息计算 glibc 和 libstdc++6 的最低版本。交叉构建时优先查询目标架构的符号表，缺失时用本机符号表核对相同的导入符号。

下例从 amd64 交叉构建 ARM64，假定归档已在 `target/` 中。

```bash
sudo apt install g++-aarch64-linux-gnu libc6-dev-arm64-cross binutils-aarch64-linux-gnu
rustup target add aarch64-unknown-linux-gnu
cargo fetch --locked
export RETALK_ORT_LINUX_ARCHIVE="$PWD/target/onnxruntime-linux-aarch64-1.24.2.tgz"
bash packaging/linux/build-deb.sh arm64
dpkg-deb -f dist/retalk_0.2.0-1_arm64.deb Depends
```

最低系统库版本取决于构建工具链和 sysroot。如需支持旧桌面，同时检查可执行文件和附带共享库，用目标系统的动态加载器或实机执行 `--check`。构建后的交互验证建议覆盖空框拟回复、换一版、多行草稿、取消、修改原稿后拒绝替换、切换输入框和升级后数据保留。
