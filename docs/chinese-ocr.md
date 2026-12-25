# 中文聊天截图识别对比

桌面版使用本地 [PP-OCRv6 Small](../assets/ppocrv6-small/README.md)。下面保留旧版和独立对照工具的历史数据，两者均未作为备用引擎打包。

## 合成样本

[测试脚本](../crates/retalk-core/tests/chat_fixture.py)用同一个联系人和七句对话绘制微信、QQ 和飞书布局，每种都有明暗两套主题。字体为 Noto Sans CJK SC。正文包含金额、合同编号和中文标点。ReTalk 在完整窗口中定位聊天区，检查是否排除了侧栏和输入区，再解析联系人与消息。

| 测试项 | 当前 PP-OCRv6 Small | 旧版 Tesseract 5.3.4 | 独立对照 RapidOCR + PP-OCRv4 |
| --- | ---: | ---: | ---: |
| 13–16 像素，100%–200% 缩放 | 42/42 | 42/42 | 42/42 |
| 10 像素，100% 缩放 | 42/42 | 6/42 | 40/42 |
| 11 像素，100% 缩放 | 42/42 | 21/42 | 41/42 |
| 12 像素，100% 缩放 | 42/42 | 30/42 | 42/42 |
| 小字联系人姓名 | 18/18 | 10/18 | 18/18 |

每条完整消息计一次，忽略普通空格，把全角和半角问号视作相同。其余标点、数字、汉字和字母须一致，漏行计为失败。当前版本的两组测试均检查联系人、时间顺序和收发方向。独立对照使用 RapidOCR 1.4.4，在已知聊天区直接读行，关闭方向分类，未测试自动分区和消息归属。

0.2.0 在 Linux x86_64 和 Wine 中运行的 Windows x64 测试程序都通过了全部 24 个场景。两端各自用 Pillow 13.0.0 和同一份 Noto 字体生成图片，分别运行对应平台的 ONNX Runtime。ARM64 另在 QEMU 下用内置微信图片验证了七条消息、联系人、金额、合同编号和文字框位置。

这些窗口重复使用同一组文案，无法据此推断真实客户端、不同字体、复杂群聊或图片消息的整体准确率。发送前仍请核对联系人、日期和金额。

## 复现当前版本

在 Linux 项目根目录下执行下列命令。需要 Python Pillow 和 Noto Sans CJK 字体集，可通过 `RETALK_TEST_FONT` 指定字体集文件。测试不访问桌面和真实聊天。

```bash
cargo test --locked --release -p retalk-core --test chinese_chat -- --ignored --nocapture --test-threads=1
```

Windows 的常规打包测试会读内置截图。要额外运行上述 24 个场景，请确保 `python3.exe` 可从 PATH 启动、已安装 Pillow，并把 `RETALK_TEST_FONT` 设为 `NotoSansCJK-Regular.ttc` 的完整路径。将免安装包解压到临时测试目录，在项目根目录执行下面的 PowerShell 命令。按需调整 `$package`。

```powershell
$package = Resolve-Path '.\target\ReTalk-0.2.0-windows-x64'
$suite = cargo test --locked --release -p retalk-core --test chinese_chat --no-run --message-format=json |
    ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.target.name -eq 'chinese_chat' -and $_.executable }
if ($LASTEXITCODE -ne 0 -or !$suite) { throw '未编译出截图测试程序' }
$exe = Join-Path $package 'chinese_chat.exe'
Copy-Item -LiteralPath $suite.executable -Destination $exe
Push-Location crates\retalk-core
try {
    & $exe --ignored --nocapture --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw '截图测试未通过' }
} finally { Pop-Location }
```
