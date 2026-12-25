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
  <a href="https://github.com/cutelulu5/retalk/releases">已发布版本</a>
  &nbsp; · &nbsp;
  <a href="docs/guide.md">安装与使用</a>
  &nbsp; · &nbsp;
  <a href="docs/guide.md#从源码构建">从源码构建</a>
</p>

## 「周五能看到初稿吗？」

同事小陈发来这条消息。你可能还得查查进度，也可能已经排到了下周二。两种情况，光标都留在聊天框里。

| 还没想好怎么回 | 想好了，想把语气放柔一点 |
| --- | --- |
| 留空，按 <kbd>Alt</kbd> + <kbd>R</kbd> | 写下「周五来不及，下周二给」，按 <kbd>Alt</kbd> + <kbd>R</kbd> |
| ![预测回复示例，先确认进度再答复交付时间](docs/images/reply.png) | ![润色草稿示例，保留下周二的交付时间](docs/images/revision.png) |

按 **Tab** 填入或替换，**Ctrl+R** 换一版，**Esc** 取消。也可以直接点浮窗里的按钮。润色时会先核对原稿，发现内容已改动就停止替换。发送前请核对姓名、金额和日期。

## 安装 0.2.0

| 系统 | 构建产物 | 用法 |
| --- | --- | --- |
| Windows 10 / 11 x64 | `ReTalk-0.2.0-windows-x64-setup.exe` | 双击安装，开始菜单启动 |
| Windows 10 / 11 x64 免安装版 | `ReTalk-0.2.0-windows-x64.zip` | 完整解压，双击 `ReTalk.exe` |
| Linux X11，Intel / AMD 64 位 | `retalk_0.2.0-1_amd64.deb` | 在安装包目录执行 `sudo apt install ./retalk_0.2.0-1_amd64.deb` |
| Linux X11，ARM64 | `retalk_0.2.0-1_arm64.deb` | 在安装包目录执行 `sudo apt install ./retalk_0.2.0-1_arm64.deb` |

本地构建产物与同名 `.sha256` 文件在 `dist/`。升级前请先退出旧进程。[使用指南](docs/guide.md)包含校验、安装、卸载和排错步骤。Linux 需要 X11 会话，暂不支持原生 Wayland。

1. 首次启动会打开设置。默认使用本机 Ollama，请先启动服务，选择已经安装的模型。也可以填写自己的 OpenAI 兼容接口或选择服务预设。
2. 点击「测试连接」，然后「保存配置」。回到聊天输入框按 **Alt+R**。再次打开应用图标即可修改设置。
3. 在「回复偏好」里写上你常用的表达方式。例如「先说结论，再说下一步」。可以给甲方、乙方、领导、同事分别设置偏好，也能新建「项目负责人」等身份，在预览时切换。

## 让回复更像你

- **按联系人记住角色**。识别出联系人后，浮窗中手动选择的角色会保存在本机。给多个账号设置不同分组，可以把同名联系人分开。
- **可选的私聊风格学习**。在「联系人」中开启后，ReTalk 会在触发时统计双方的表达习惯。你可以为某个人指定称呼、只用手写偏好、停用学习或清除记录。默认关闭。
- **选择生成方式**。支持本机 Ollama、DeepSeek、通义千问、硅基流动、OpenAI 预设与自定义服务。可调输入字数、输出上限、超时、温度和流式输出，支持检测模型的深度思考开关。

<details>
<summary>查看四个设置页面</summary>

| 模型服务 | 回复偏好 |
| --- | --- |
| ![配置服务、生成参数和思考模式](docs/images/config.png) | ![编辑通用偏好和自定义身份](docs/images/styles.png) |
| **联系人** | **通用设置** |
| ![按账号分组管理联系人画像，示例中已开启学习](docs/images/contacts.png) | ![设置触发键、默认角色、脱敏和排除应用](docs/images/system.png) |

</details>

## 聊天内容去了哪里？

截图在本机用 [PP-OCRv6 Small](docs/chinese-ocr.md) 识别。ReTalk 不上传截图。生成时，识别到的会话文字、草稿和相关偏好会发给**你选择的模型服务**。需要文字也留在电脑上时，请使用本机运行的模型。

联系人画像只保存在本地 SQLite 数据库，包含备注、偏好、表达统计和去重标记，不存聊天原文或截图。通用设置可开启敏感信息脱敏、排除指定应用。识别和脱敏都可能遗漏。密钥优先写入系统凭据库，无法使用时可能写入本机明文文件。详见[数据与凭据](docs/guide.md#数据与凭据)。

---

[使用指南](docs/guide.md) · [设计文档](DESIGN.md) · [反馈问题](https://github.com/cutelulu5/retalk/issues)
