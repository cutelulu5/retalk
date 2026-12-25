ReTalk · Windows 10 / 11 x64

首次使用
  免安装版请先完整解压，保留两个 DLL 和 ocr-models 文件夹。
  双击 ReTalk.exe，选模型服务，填写地址、模型名和必要的 API Key 后保存。
  若使用本机 Ollama，请先启动服务并选取已安装的模型。首次使用可点击“测试连接”。
  再次打开程序，或点击任务栏通知区域的 ReTalk 图标，可修改设置。右击图标可退出。

使用方法
  在聊天输入框按 Alt+R。空框预测回复，有文字时润色草稿。
  Ctrl+R 换一版，Esc 取消，Tab 填入或替换。请核对后自行发送。
  建议让聊天应用和 ReTalk 都用普通用户权限运行。
  部分自绘输入框需要模拟复制和粘贴。请在通用设置里排除敏感应用。

数据
  截图在本机识别。可见会话文字、草稿与相关偏好会提交至你选择的模型服务。
  联系人学习默认关闭，开启后使用本机 SQLite。配置、角色和联系人保存在
  %APPDATA%\retalk，卸载或删除程序目录会保留这些数据。
  密钥优先存入 Windows 凭据管理器，保存失败时可能以明文写入该目录的 secrets.toml。
  如需避免明文文件，请使用 env://环境变量名。勿分享个人配置目录。

故障排查
  双击 check.cmd 查看自检结果。若本地 OCR 提示运行库加载失败，
  请确认文件完整，必要时安装 Microsoft Visual C++ x64 运行库再重启 ReTalk。
  https://aka.ms/vs/17/release/vc_redist.x64.exe
  本包已带中文 OCR 模型。若文件损坏，程序可联网下载并校验模型到本机缓存。
  设置环境变量 RETALK_OCR_OFFLINE=1 可禁止模型自动下载。

  https://github.com/cutelulu5/retalk
