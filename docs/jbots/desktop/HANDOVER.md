# JBots 桌面交接 · P0-06H

**U10 第二阶段 · 仅本地同步分支**：以 `e90596b47` 为业务底稿，整合 `develop` 至 `6abb88884` 的历史，沿用主线 2.0.7 / 23 和原构建标记。未合入 `develop`，未重新打包或发布。 [同步记录](../UPSTREAM-SYNC.md)。此前 Sync 包 Token 动效由用户确认，桌面可用列宽 ≥600 px、平板 ≥550 px，后续修复尚未重包实测。

**同步候选增量 `6abb88884`**：用量摘要跟随设备远控授权，按实际模型设备订阅，补齐远程会话、平板双环和消耗动效。保留切机及撤权保护。服务 24 项、NSH 38 项通过（含模拟横竖屏），不代表真机验收。下方 `87e0811b4` 为上一轮基准。

## F05 · 供应商用量与双环

[主线 F05](../F05.md) 的 Ubuntu 独立测试版于 2026-12-29 经用户验收。同步树按 `87e0811b4` 接入本机模型设置、按设备只读订阅和输入区双环，未重新打包。候选需复验主栏、副栏和 BTW、F07 窄窗共存、切换设备及授权撤回；真实手机和 Fleet 联调另验。见[同步记录](../UPSTREAM-SYNC.md)。

## F07 · 同步工作树联合适配

主窗口用户已验收 `12c0efec0` 对应六项版。当前隔离树适配共享 SessionPane 主消息区，排除副栏及 BTW，复用侧栏顺序和图标。已修复右栏归属及列宽手柄避让，见[同步记录](../UPSTREAM-SYNC.md)。用户已反馈完成 Ubuntu JBots Sync 独立包测试，未逐项确认。其后修正选区定位与不可用工具的关闭逻辑，旧包不含这两处变动。仍待实机复验动画后选区、断线关闭、窄窗拖动、分屏及终端和浏览器状态。

## 2.0.7 · 桌面更新修复（develop 历史证据，非同步包）

桌面、安卓（versionCode 23）、飞牛统一为 2.0.7。以下证据来自基于 2.0.6 的本地修复验证，不代表云端发行或原位升级已通过。

Ubuntu GUI 没有 HTTPS/ALL 代理环境变量，GNOME 使用手动代理。GitHub 安装包入口直连 8 秒无首字节，使用系统代理约 0.93 秒返回跳转，CDN 分段读取成功。Linux 桌面更新请求现优先显式环境代理，否则读取 GNOME 手动 HTTPS 代理，遵守两种绕过列表；不配置全局代理，不处理 PAC。原生调度启用后启动约 5 秒联网，不被目录缓存跳过；成功 6 小时、失败 30 分钟再查。离线保留已有提示，下载和安装仍需重新验证双目录。侧栏、账号菜单、关于页区分连接、重试、百分比、校验与安装。

限额串行：Linux 桌面库和测试目标 `cargo check` 通过；侧栏 5、更新状态 12、服务 14 项通过，类型检查及三语审计通过。`openbitfun-services-core` 启用 `jbots-updates,process-runtime`，另单跑默认忽略的 `live_linux_native_download`，按 2.0.5 身份从公开双签名目录下载 2.0.6 Linux AppImage 至临时目录，213211640 字节、摘要通过，67.21 秒。未替换现用程序，未验证安装重启、GUI 实际启动计时、Windows/macOS 或远程场景。

## P0-08G · 桌面入口和安装回执

[范围和真机清单](../P0-08.md)。中文账号行显示「更新 → 百分比 → 重启」（待安装时），英文保留 Update / Restart。用户主动下载且未取消、通过复验、无占用时直接交接安装，不额外要求点击重启。恢复的待安装包不自动续装。Windows 兼容旧回执，Linux 早退保留备份；重启回执不代替新版启动验收。

本地串行限额：NSH 主窗口 4 项、更新面板及状态 12 项通过，含中文切换、账号行点击及重试通知不遮挡；类型检查及三语审计通过。事件归属 2 项通过；服务更新 12 项通过、5 项默认忽略，其中双签名夹具另用本地 2.0.3 已发布清单单独运行通过。Linux 临时目录假进程等待退出、启动存活与早退回执模拟通过（隔离消息总线，未验证系统通知）。Linux 桌面库和测试目标 cargo check 通过，2 条已有未用导入警告，未执行桌面 Rust 测试二进制。未做 Windows、macOS 编译及实际安装、Linux 授权替换或四种远程场景实测。未变更版本及发行资产。

## P0-08F · 本机一键更新

仅本机桌面可发起。复用 OpenBitFun 的平台选包、流式下载、进度与取消、包验签、缓存记录、安装命令与重启请求；下载源、目录公钥、单包签名及检查点仍属于 JBots。点击「立即更新」后下载、验证并再次校验签名目录和包，任务、传输或远控占用时提示稍后重试安装。仅恢复快照不自动重启。

- Linux：标准 `/opt/JBots/JBots.AppImage` 调用现有授权助手，保留 AppArmor 和旧包备份。便携运行不替换任意路径。
- Windows x64：按本机注册信息区分安装版与便携版，维护进程等待退出。安装器遵循原安装范围和 UAC，便携版启动失败可恢复旧目录。
- macOS Intel / Apple Silicon：DMG 仅用于手动安装。原生更新解包已验签的 `.app.tar.gz`，检查唯一 `JBots.app`、应用身份、版本、代码签名与运行架构，复用上游替换及失败回退流程，再请求重启。须从可写目录中的已安装应用运行，不清理隔离属性或绕过系统策略。

验收需要两个连续的版本。旧版 macOS、Windows 安装版客户端不包含新安装器，首次迁移仍需手动安装。系统授权、Gatekeeper、拒绝退出、安装后启动失败与远程占用需分别实测；安装交接不是启动成功。

[P0-08D](../P0-08.md)｜已安装的 Ubuntu AppImage 走原安装事务，Windows 便携版走维护程序。手动包仅定位已验文件。切勿将早期启动观察当作业务健康检查。 本地定向验证，未在真实设备升级。

[P0-08C](../P0-08.md)｜复用关于页和本机自动检查，按系统、架构及 Windows 包型选择目标。Linux 单库编译和界面模拟通过，未实机验证。目录默认关闭，不执行安装。

[开发入口](../README.md) · [总交接与历史证据](../HANDOVER.md) · [分工方案](../P0-06H.md) · [构建指南](../DEVELOPMENT.md) · [上游同步](../UPSTREAM-SYNC.md)

## 基线与状态

- H1/H2 盘点以 `develop` 的 `cbc9645c1` 为锚点，对照 `d88e67b1c..cbc9645c1`（起点是 OpenBitFun 2.0 Preview 初始基线，不是最新上游）；当时仅做盘点与交接。用户现已授权完整 P0-06H，下文按当前工作树中可见的迁移更新入口，不将未提交变化归入历史提交或视作验收通过。
- H8 已生成 Ubuntu 2.0.0 AppImage；包内 Web、隔离单实例和模拟安装回退通过。详见[本地验收记录](../P0-06H.md#六本地验收记录)。
- **用户实测**：Ubuntu x86_64 桌面 2.0.0 AppImage + 飞牛 Server 2.0.16 + 安卓构建 15，五项联测已确认；Ubuntu 安装启动、单实例与 AppArmor 另有[历史记录](../archive/HANDOVER-before-H2.md)。不把旧版十项验收拼为本轮明细，也不把 CI 算作其他桌面平台实测。
- **CI / 发行**：`06f22d1b4` 桌面四个构建目标成功：Linux x64 AppImage、Windows x64 安装包与便携 ZIP、macOS ARM64 和 x64 两个 DMG，共五包。草稿未发布；这不是 `cbc9645c1` 的新构建记录，也不证明 Windows/macOS 安装、签名或远控实机通过。

## H3～H7 当前入口与兼容边界

| 阶段 | 实现位置、保留入口及检查点 |
|---|---|
| H3 构建与产物 | `products/jbots/desktop/linux.json`；`scripts/jbots/desktop/` 下的 `ci-desktop.mjs`、`linux/{AppRun,install-appimage.sh,package-linux.sh}`、`windows/windows-tar.mjs`。共享脚本在 `scripts/jbots/shared/`，收集实现在 `scripts/jbots/release/collect.mjs`。`scripts/jbots/build.mjs` 不变，旧配置和脚本路径通过链接、转发或再导出兼容；`.github/workflows/jbots-desktop.yml` 仍调用旧入口。Linux 包与摘要归 `dist/jbots/desktop/`，同时保留 `dist/jbots/` 同名文件（硬链接或复制）。CI 暂存 `dist/jbots-ci/`，`ci-desktop.mjs collect` 输出 `jbots-release/`；本地 `node scripts/jbots/build.mjs release collect` 输出 `dist/jbots/release/`，只归集桌面包，不发布。历史固定版本草稿工作流已退役。 |
| H4 共享展示 | `src/nsh-ui/src/jbots/shared/` 下的 `components/JBotsDeviceStatus.tsx`、`devices/jbotsLocalName.ts`、`product/{productArtwork,productLinks}.ts`、三语 `locales/`；保留通用 i18n 与旧模块导出。`src/nsh-ui/test/jbots/shared/` 放品牌和链接用例，旧 `.test.*` 入口仍导入用例。核对三语、主题、四种在线/权限组合、未知权限与移动设备无盾牌。 |
| H5 分端页面 | `src/nsh-ui/src/jbots/shared/entry/JBotsConnectionsPage.tsx` 按 `controllerPort()?.bindNas` 分流；`desktop/settings/` 下的 `DesktopConnectionsPage`、`DeviceDirectory.tsx` 和 `desktop/account/AccountJoin.tsx` 保留桌面布局与意图，复用 `AccountDevicesPage`、`AccountAuthModal`、旧 `profile`/`devices` 路由。桌面用例在 `src/nsh-ui/test/jbots/desktop/`，旧 `test/jbots-connections.test.tsx` 可继续运行。当前清空别名只由桌面本机入口开启 `openRenameDevice` 的 `allowClear`；需复核恢复原名、默认弹窗不变及移动/默认产品分流。 |
| H6 飞牛依赖 | `src/apps/relay-server/jbots-admin/src/{views,components,api,utils,styles}/` 和 `src/crates/services/relay-service/src/jbots/{account,devices,admin,router,storage}/`；桌面仍走原目录、撤销和绑定接口，飞牛保留 `routes/devices.rs` 和原路由导出。核对旧绑定、混版本目录、升级保留数据和撤销重绑；飞牛产物与实机记录由[飞牛交接](../fnos/HANDOVER.md)维护。 |
| H7 宿主与契约 | `src/apps/desktop/src/jbots/`：`account.rs`（`NasScope`、心跳与撤销）、`devices.rs`（`managed_devices`、`nas_targets`、`check_nas_target`、`sync_inbound_access`）、`login.rs`、`presence.rs`、`remote.rs`。`api/{account_directory,remote_connect_api}.rs`、`mesh/{mod,route}.rs`、`fleet/mod.rs` 与 `backend_protocol/` 仍是通用接入点。`src/apps/desktop-nsh/native/src/jbots/{mod,linux}.rs` 处理产品链接和 Linux 桥，保留 NSH 的 C ABI 边界。共享实现位于 `src/crates/services/services-integrations/src/{account_identity,remote_connect}/jbots/`；`src/crates/contracts/product-domains/src/jbots/device_group.rs` 的 `is_device_group_account_id` 由原 `account.rs` 再导出。保留 `account_github_start` 的旧空参数、命令调度生成链、持久化和 Link/OBP 授权边界。 |

## H8 回归入口与证据边界

- **构建**：先 `node scripts/jbots/build.mjs check`，再按需选 `desktop --profile release-fast` 或 `appimage --profile release-fast`。Linux 在 `dist/jbots/desktop/` 校验 `SHA256SUMS` 并比对旧路径；限双核、内存 7/8 GiB、无交换、Cargo/CMake 单任务，同用户跨工作树锁冲突退出 75，限额失败不降级。桌面 CI 手动和标签只产 Actions 附件。按 [P0-06I](../P0-06I.md) 更新 `release.jsonc` 的 `desktop`，指定 `platform` 可只补一个桌面平台。
- **定向入口**：`node --test --test-concurrency=1 scripts/jbots/{build,limits,web,windows-tar}.test.mjs`；Linux 用 `scripts/jbots/desktop/linux/` 下的 `test-appimage-install.sh`、`test-linux-instance.sh <AppImage>`、`test-linux-web.mjs <AppImage>`。在 `src/nsh-ui` 跑 `nsh check`，按改动选 `nsh test test/jbots-connections.test.tsx`、`test/product-brand.test.tsx`、`test/product-links.test.ts` 或登录、侧栏用例；涉及三语、主题或工作流则跑相应审计。后端按需用 `cargo check -p openbitfun-desktop --lib`、`cargo test --locked -p openbitfun-desktop --lib nas_control_targets` 和 `pnpm run desktop-nsh:check-dispatch`，门禁改动用 `cargo test --locked -p openbitfun-obp --features server --lib inbound_`。
- **实机与远程**：本地构建和隔离测试不等同于实际升级。Windows/macOS 安装、保留数据升级、签名/公证及远控不能用历史 CI 代验。公网/设备中继、NAS 失联后撤销分别记录；Ubuntu 三端历史联测不替代 SSH 远程工作区、独立 Fleet 设备路由、浏览器/IM 远控或脱机派发验收。

## 上游同步与回退检查点

1. **入口与发行**：并排核对新实现、旧链接/转发、工作流、产物摘要和五包资产名，特别是 Windows 系统 tar、上游 `scripts/package-desktop-nsh-{linux,macos,windows}.mjs`、产品投影及 Web 包。切回上一版也要整套匹配，不能混用脚本、原生壳、后端、Web 包或摘要。Linux 固定 `/opt/JBots/JBots.AppImage`，AppArmor 仅针对该路径，不关闭系统限制。
2. **默认行为与数据**：在隔离测试目录对照 OpenBitFun 和 JBots 的双开、单实例、托盘、本机浏览器访问和升级。保留 `com.jbots.desktop`、`jbots` 数据命名空间、配置、会话、绑定与凭据；确认空服务/更新不回落上游且不影响用户模型端点。回退不清数据、不改数据路径或兼容标识。
3. **跨版本权限**：管理视图 `GET /directory/api/devices?view=management` 由 `x-jbots-device-directory: 1` 标记，认证轮询 180 秒的目录在线不等于 Link 可达。只有明确在线、允许、兼容且 Link 可达的电脑可控；旧载荷的未知权限、缺失形态不猜。核对禁控只断入站、出站仍可用；离线/禁控不是撤销，NAS 失联不保证即时撤销；不重放已派发且结果未知的 RPC。共享负责人复核 Link、OBP、EasyTier 补丁说明与飞牛端兼容，桌面不接管通用实现。
4. **隔离与回退**：实际同步另属 P0-09，按[同步指南](../UPSTREAM-SYNC.md)先记共同祖先和两侧提交，只在隔离工作树审查上游差异、重建与回归；上游只读拉取，不动 `feature/bot`。失败停止当前阶段；未提交时保留并行改动，不重置或清理共享树；演练合并只在隔离目录中撤销，已共享变更用独立回退提交。保留上次验证的产物和草稿附件，未经批准不替换附件、不部署、不推送、不发布。
