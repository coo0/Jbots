# 常见问题

了解支持的平台和模型、MIT 许可的范围、账号要求和数据存放位置，以及升级后如何重新连接设备。

## OpenBitFun 是什么？

OpenBitFun 是面向软件开发的开源 AI 智能体工作区。智能体可以读写项目文件、执行终端命令、运行测试，并把改动交给你检查。你可以在桌面端或命令行里工作，再用手机或浏览器继续同一会话。

## OpenBitFun 支持哪些平台？

桌面端和 CLI 支持 macOS（Apple 芯片和 Intel）、Windows（x64）和 Linux（x64 和 ARM64）。Android、iOS 和鸿蒙手机应用用来控制运行桌面端或 CLI 守护进程的电脑。每个版本提供的安装包以 [GitHub Releases](https://github.com/openBitFun/OpenBitFun/releases) 为准。[移动端指南](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/mobile-nsh/README.md)介绍了如何从源码构建手机应用。

## 可以使用哪些 AI 模型？

你可以用自己的凭据添加内置供应商，或接入自定义端点。自定义端点支持 OpenAI chat completions、OpenAI responses、Anthropic messages 和 Gemini generateContent 格式。主模型、快速模型和经济模型可以分别指定，设置步骤见[模型与供应商](https://docs.openbitfun.com/zh/reference/setting.ai.models/)。

## 可以和 Claude Code、Codex 或 Cursor 一起使用吗？

可以。OpenBitFun 能发现 Claude Code、Codex、OpenCode、Cursor、DeepSeek Harness、Pi 和 Zcode 的已有内容。发现的 Skills 可以直接使用，历史会话会在独立分支上继续，MCP 服务器和 Hooks 在检查冲突后即可导入。详见[兼容性说明](https://docs.openbitfun.com/zh/reference/feature.ecosystem-compatibility/)。

## OpenBitFun 开源吗？哪些服务可能收费？

核心代码采用 [MIT 许可](https://github.com/openBitFun/OpenBitFun/blob/main/LICENSE)。随包分发的其他组件各有[许可声明](https://github.com/openBitFun/OpenBitFun/blob/main/THIRD_PARTY_NOTICES.md)。模型供应商和托管服务各自规定使用条款。运行大型任务前，建议先核对所用模型的价格和可用额度。

## 需要注册账号或自建服务器吗？

在本机工作，或连接 SSH 主机、Docker 容器，都无需登录 OpenBitFun 账号。你仍需具备所选模型和工作区的访问权限。通过官方手机应用或[浏览器](https://super.openbitfun.com/)控制电脑时，两端都要登录同一账号。使用官方服务无需自建服务器。

## 文件和会话数据存在哪里？

会话历史保存在运行该会话的主机上，项目文件保存在所选工作区。远程客户端按需从主机读取这些内容。重要资料请另行备份。

设备之间的控制消息采用端到端加密。托管服务会处理账号、设备和路由信息。模型请求、聊天机器人消息和发布的 Pages 网页各有自己的数据传输路径，详见[连接与隐私常见问题](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/relay-server/FAQ.zh-CN.md)。

## 从 1.x 升级后，哪些数据可以沿用？

2.0 可以读取 1.x 保存的会话、工作区和设置。远程控制要求两端都使用 2.0。请先[更新两端应用](https://openbitfun.com/zh/download)，再用同一账号登录。旧版中继邀请已无法用于配对。

## 为什么在设备列表里看不到我的电脑？

检查电脑是否保持唤醒和联网，桌面端或 CLI 守护进程是否正在运行，以及是否允许本机被控制。再核对两端的登录方式。即使用的是同一个邮箱，GitHub 登录和邮箱验证码登录也会创建两个独立账号。请在两端用相同方式登录，再打开[设备列表](https://playbook.openbitfun.com/capabilities/feature.remote-connect/)。
