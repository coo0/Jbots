# 跨设备工作

在服务器上打开项目，用手机接着看电脑上的会话，或把长任务交给一台能持续在线的主机。

## 打开远程工作区

如果项目位于 SSH 主机、Docker 容器或 Windows 电脑的 WSL 发行版中，可以使用[远程工作区](https://playbook.openbitfun.com/capabilities/feature.remote-workspaces/)。

1. 点击侧边栏的 **+**，选择 SSH、Docker 容器或 WSL。
2. 选择目标环境。使用 SSH 时，可以选择已保存的连接，或从 `~/.ssh/config` 导入主机并测试连接。
3. 打开目标环境中的项目文件夹，在工作区终端运行 `pwd` 核对当前目录。

文件操作和终端命令都在所选环境里执行。如果提示缺少构建工具，请检查目标环境中的安装情况。

## 用手机或浏览器继续会话

让运行桌面端或 CLI 守护进程的电脑保持唤醒和联网。在桌面端的**设置 → 账号 → 个人资料**中登录，并确认已允许本机被控制。在 2.0 手机应用或[浏览器控制端](https://super.openbitfun.com/)用相同方式登录同一账号，选择这台电脑，打开已有会话。

电脑会继续执行任务，你可以在手机上查看进度、处理审批。如果还要操作整台电脑的屏幕，需要在被控电脑上单独开启[远程桌面](https://playbook.openbitfun.com/capabilities/feature.remote-connect/)。

## 在多台电脑之间切换

当多台电脑同时在线时，在侧边栏展开设备，即可查看它的工作区和会话。打开终端前先核对设备名称。例如，你可以坐在笔记本电脑前，选中 Linux 服务器，查看服务器上的构建日志。需要多台设备协作时，参阅 [Fleet 使用指南](https://playbook.openbitfun.com/capabilities/feature.fleet/)。

## 把长任务派发给另一台主机

[远程派发](https://playbook.openbitfun.com/capabilities/feature.detached-dispatch/)会让目标主机在独立的 Git 工作树里执行任务。若目标是 SSH 主机，先在主机上安装兼容的 CLI，保存 SSH 连接，再从输入框下方的**本机**菜单选择该主机。若目标是同账号下的在线设备，直接告诉智能体要把任务派发到哪台设备。

等目标主机确认接收任务后再断开连接，并让目标主机持续运行。重新打开会话可以查看进度、处理待审批的请求，检查改动后再同步回本机。
