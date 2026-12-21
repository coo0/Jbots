# JBots 开发交接 · 2026-12-21

P0-05：Ubuntu x86_64 的 `release-fast` 桌面包和本地试制 AppImage 已启动。用户确认程序坞图标与悬停名称正常；Linux 托盘改用 `tray-linux.png` 后，正常用户实例的 StatusNotifierItem 在 16、24、32 像素均返回透明底、放大的薄荷绿 J，用户已目视确认新版顶栏。

P0-05A：`node scripts/jbots/build.mjs linux --profile release-fast` 已在 Ubuntu 24.04 x86_64 生成 `dist/jbots/` 下的 2.0.0 AppImage、DEB、tar.gz 和 SHA256SUMS。产品与打包聚焦回归 58 项通过；使用本地已校验 runtime。两包解包比对通过，独立 HOME/XDG、Xvfb 和 D-Bus 下分别启动 AppImage 与 DEB 解包程序，日志均出现 `backend ready`，后端路径均属于各自包。APT 模拟只新增 jbots-desktop。未实际安装到宿主、未验证升级卸载、缺依赖环境、ARM64 或远程场景。后续按[开发指南](DEVELOPMENT.md)在干净系统做安装验收；注意此前用户桌面入口指向 `target/` 下的试制包，并非新 `dist/` 产物。

先看[开发入口](README.md)，执行 `git --no-pager status -sb` 和 `git --no-pager log -3 --oneline`。以下为本次交接时的代码版本，不要求将新分支回退到旧提交。

| 代码节点 | 已知进度 |
|---|---|
| `d88e67b1c` | OpenBitFun `release/2.0.0-preview` 初始基线，不等于实时上游头 |
| `96f6a5fe3` | P0-01 Bot 原型快照，留在 `feature/bot`，不整支合入 develop |
| `c5c938c45` | P0-03、04A/B：产品入口、数据和品牌隔离；Mac 已确认双开、图标、托盘、模型与历史隔离，其他平台及卸载仍待验 |
| `b9c073a5d` | P0-04C 服务、外链及更新独立配置；尚无新包完整实机验收结论 |

P0-05C1：桌面构建复用产品彩色 J 和应用图标，覆盖欢迎页、登录页与弹窗、关于页及共享标志；三语 96 个键使用产品名称模板，保留协议、署名和法律声明。Ubuntu x86_64 release-fast AppImage 校验通过，独立 HOME/XDG 和 D-Bus 下实际启动并确认 backend ready，已退出测试实例。25 项聚焦回归及临时登录/关于页挂载测试通过。备份并替换已安装 AppImage 后，用户确认 Ubuntu 显示正常。未验证其他平台、远程场景或 DEB。

## P0-05B 本机进度

P0-05A 已在本地 develop 提交为 `6b8828947`。Linux 发行包通过 `singleInstance` 和 `com.jbots.desktop` 在同一用户会话转发重复启动；启动器只在主 NSH 引擎初始化后启动后端。Ubuntu 24.04 x86_64 的 `release-fast` 新包在独立 Xvfb / D-Bus 会话中双向交替启动，主 PID 不变；另测四个并发冷启动，只有一个后端。临时 HOME 下跟踪首次启动文件访问，SSH 读取 `data/jbots/ssh`，未访问预置上游目录。未迁移或删除上游数据。旧版未开启单实例，不会自动接管。本机已安装至 `~/Applications/JBots/JBots.AppImage`，更新用户级菜单并从进程核实 APPIMAGE 路径。菜单、直接启动交替重复两轮，主 PID 不变；原版进程保持运行。两产品配置、模型目录、日志、项目目录和设备身份文件属于不同文件系统对象；抽查打开文件时未见交叉访问。实际桌面从托盘隐藏后经菜单重新启动，托盘动作由“显示主界面”切换为“隐藏主界面”，主 PID 不变。`target` 旧包仍能独立启动，已退出旧实例。未覆盖跨桌面会话、显式配置覆盖、模型/密钥/历史/MCP/Skills/插件完整读写、实际远程连接。

## 从哪里继续

1. **服务器**：按[搭建指南](SERVER-SETUP.md)初始化，跑[聚焦回归](DEVELOPMENT.md)。上次本机 43 项产品测试、23 项模型配置转换测试和 1 项技能源测试通过。CLI 完整离线测试曾缺 `arboard 3.6.1`；在允许下载依赖的环境重新验证，不算已通过。可先准备 P0-05 Linux 构建，不以它替代 Mac 验收。
2. **Mac，P0-04C**：确认构建退出码、最终应用路径和签名；若无可验证产物重新构建。分别用干净测试环境和保留历史的 JBots 验证冷启动与恢复。确认工作区、历史会话和模型设置仍在，由用户发送一句测试消息。记录是否成功，不记录消息、密钥或完整 URL。
3. **外部服务**：记录新进程、时间范围，依次检查关于、更新、手机、登录、市场、浏览器新页。空配置时无上游登录、目录重连、市场或更新请求；首页为空白，手机不生成二维码。区分用户模型流量、另开的 OpenBitFun 和 JBots。只看域名、状态及时间，注意 `openbitfun.com` 及子域和上游 GitHub Release 路径。日志无命中不足以证明无请求，缺少进程级网络证据时标记未验证。
4. **验收记录**：在 [P0-03](P0-03.md) 记提交、平台、步骤、预期、观察和未覆盖项。再按[路线](ROADMAP.md)推进三平台发行、中转、手机、更新及同步演练。待批准后再恢复 Bot；桌面退出 Worker 随之停止。

给新会话的起始指令：先读根目录 AGENTS.md 和 docs/jbots/HANDOVER.md，核对当前分支与环境，先做尚未完成且本机可验证的项目；不要自行合并上游、发布或迁移个人数据。
