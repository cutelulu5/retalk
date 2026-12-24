<p align="center">
  <img src="assets/icons/retalk.svg" width="80" height="80" alt="ReTalk 标志">
</p>

<h1 align="center">ReTalk</h1>

<p align="center">
  <strong>在聊天框里，把话说到点上。</strong><br>
  按下 <kbd>Alt</kbd> + <kbd>R</kbd>，空框帮你拟回复，有草稿就帮你润色。<br>
  先看预览，满意再填入。发送键留给你。
</p>

<p align="center">
  <a href="https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_amd64.deb"><strong>下载 AMD64</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_arm64.deb"><strong>下载 ARM64</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/cutelulu5/retalk/releases/tag/v0.1.2">版本说明与校验文件</a>
  &nbsp; · &nbsp;
  <a href="docs/guide.md">使用指南</a>
</p>

## 「周五能看到初稿吗？」

同事小陈发来这条消息。你可能还得查查进度，也可能已经排到了下周二。两种情况，光标都留在聊天框里。

| 还没想好怎么回 | 想好了，想把语气放柔一点 |
| --- | --- |
| 留空，按 <kbd>Alt</kbd> + <kbd>R</kbd> | 写下「周五来不及，下周二给」，按 <kbd>Alt</kbd> + <kbd>R</kbd> |
| ![预测回复示例，先确认进度再答复交付时间](docs/images/reply.png) | ![润色草稿示例，保留下周二的交付时间](docs/images/revision.png) |

浮窗就在输入框旁边。按 <kbd>Tab</kbd> 填入或替换，<kbd>Ctrl</kbd> + <kbd>R</kbd> 换一版，<kbd>Esc</kbd> 取消。你也可以直接点击浮窗里的按钮。

## 让回复更像你

- **同一句话，换个语气。** 给领导先说结论，跟同事自然一点。可在浮窗里切换甲方、乙方、领导或同事。识别出联系人后，ReTalk 会在本机记住你选的角色。
- **光标停在句中也能改整段。** ReTalk 从编辑器读取光标前后的文字，包括滚动到上方的内容。预览期间改过原稿，回填前会核对，避免覆盖新内容。
- **模型由你选。** 内置 DeepSeek、通义千问、硅基流动、OpenAI 和本机 Ollama 预设，也能填入自己的 OpenAI 兼容接口。输出上限设为 `0` 时，长度由模型服务决定。超时设为 `0` 时，客户端会持续等待，随时可取消。

<details>
<summary>查看模型服务与通用设置</summary>

| 模型服务 | 通用设置 |
| --- | --- |
| ![选择模型、测试连接并调整生成偏好](docs/images/config.png) | ![设置触发键、默认角色、脱敏与排除应用](docs/images/system.png) |

</details>

## 安装与第一次使用

当前提供 **Linux X11** 环境的 Debian 系安装包，适用于使用 X11 的 UKUI 等桌面。原生 Wayland 暂未支持。运行 `dpkg --print-architecture` 可确认架构。

| 你的电脑 | 安装包 | 校验文件 |
| --- | --- | --- |
| Intel 或 AMD 64 位 | [amd64.deb](https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_amd64.deb) | [SHA-256](https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_amd64.deb.sha256) |
| 64 位 ARM（AArch64） | [arm64.deb](https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_arm64.deb) | [SHA-256](https://github.com/cutelulu5/retalk/releases/download/v0.1.2/retalk_0.1.2-1_arm64.deb.sha256) |

把对应架构的两个文件放在同一目录，在该目录运行以下命令。**升级前**请先在浮窗右上角选择「··· → 退出 ReTalk」，避免旧进程继续响应热键。

```sh
deb="retalk_0.1.2-1_$(dpkg --print-architecture).deb"
sha256sum -c "$deb.sha256" && sudo apt install "./$deb"
```

1. 从应用菜单启动 **ReTalk**。选择模型服务，核对模型名，按需填入 API Key。本机 Ollama 需已启动并装好对应模型。
2. 点击「测试连接」，然后「保存配置」。再次打开应用图标就能修改设置。
3. 回到聊天窗口，点一下输入框，按 <kbd>Alt</kbd> + <kbd>R</kbd>。发送前请核对姓名、日期和承诺。

想确认版本和本地 OCR 是否可用？运行 `retalk --check`，它不会截图或请求模型。

## 聊天内容去了哪里？

按热键后，ReTalk 在本机用 Tesseract 从当前窗口识别**聊天对象和可见记录**。草稿直接从编辑器读取。截图留在本机，生成时会把识别到的上下文、角色和草稿等文字发给你选择的模型服务。想让文字也留在本机，可以使用本地运行的模型。

「通用设置」可开启敏感信息脱敏，也能排除指定应用。识别和脱敏都有可能遗漏。密钥优先写入系统凭据库，不可用时会写入本机私有的明文文件。详见[凭据存储和配置](docs/guide.md#配置)。

---

[安装、排错与源码构建](docs/guide.md) · [设计文档](DESIGN.md) · [反馈问题](https://github.com/cutelulu5/retalk/issues)
