# P0-03 / 05：JBots 各端更新与发布独立化清单

基线：`develop` / `d88e67b1c31abb1fac4173ee284de54793aacdfd`。下文路径相对 `jbots-desktop/`，行号对应基线。只查提交内跟踪文件；不验证线上可达性、已发产物、组织配置或密钥，不运行构建、测试、应用或发布流程。“验收”均为后续条件，并非本次执行结果。

- [ ] **桌面：Windows、macOS、Linux 的发现和安装**
  - **现状：** 运行时是原生 NSH，不是 Tauri；`TAURI_*` 是沿用的打包变量/签名格式（`AGENTS.md:5`，`scripts/ci/desktop-release-env.mjs:4-16`）。三端有更新检查和本机安装入口；已定位菜单和关于页主动触发，不能据此认定冷启动自动检查；Windows 区分安装器和便携 ZIP，Linux 用 tar，macOS 更换 App bundle（`src/apps/desktop/src/backend_protocol/native_commands/update.rs:36-76,838-895`）。默认先访问 `https://github.com/openBitFun/OpenBitFun/releases/latest/download/latest-v1.json`，传输/HTTP 失败才走 `https://openbitfun.com/release/latest-v1.json`；成功响应若 JSON 无法解析不会切备源。编译可注入主备地址，运行时地址覆盖仅调试构建（`src/apps/desktop/src/api/system_api.rs:10-20`，`src/apps/desktop/src/backend_protocol/native_commands/update.rs:103-125,183-212,224-255`）。
  - **现状：** 用编译进后端的 `OPENBITFUN_NATIVE_UPDATER_PUBKEY`（兼容 `TAURI_UPDATER_PUBKEY`）；无公钥不启用应用内更新。清单按 SemVer 和 native 平台/包型选包，未见清单本身独立验签；归档或安装器下载落盘、复用缓存、安装前验 SHA-256/Minisign，Windows 安装器交接也复验。缓存摘要不替代签名（`src/apps/desktop/src/backend_protocol/native_commands/update.rs:90-100,183-212,445-455,556-609,714-735,838-884`，`src/apps/desktop/src/api/update_api.rs:249-327`，`src/apps/desktop/src/update_maintenance/windows.rs:79`）。
  - **最小改造：** JBots 构建显式注入自有主备源和公钥；缺配置禁止产出可发布包，开发包保留禁用更新行为；更新提示指向自己的下载入口。保留现有包型和验签路径，不把上游地址/公钥当兜底。地址与密钥同时切换；已发行旧客户端默认走官网下载可信安装包迁移，不改上游 feed、不默认新增上游信任。
  - **验收：** 三端用各自正式包从旧版升级；Windows 安装版/便携版分别验，macOS 再检 Gatekeeper 和公证；仅接受 JBots 签名，错钥、缺签、篡改、缓存损坏及同版/低版不安装；主源故障时只访问 JBots 备源。

- [ ] **渠道、GitHub Release 与网站镜像**
  - **现状：** `release-please.yml` 是手动触发入口，默认 beta 且不发布；桌面另有 Release/手动打包和成品补发；夜构有定时/手动入口，且构建环境显式指向上游稳定 feed，并非自动使用 nightly feed（`.github/workflows/release-please.yml:3-26`，`.github/workflows/desktop-package.yml:3-24,1388-1458`，`.github/workflows/publish-ready-desktop.yml:3-17,145-165`，`.github/workflows/nightly.yml:3-10,150-175`，`.github/workflows/nightly-artifacts.yml:233-235`）。
  - **现状：** `scripts/release-channel.mjs:1-18,22-54` 的桌面 `latest-v1.json` 地址矩阵：GitHub 稳定走 `releases/latest/download/`，v1 beta 走 `releases/download/channel-v1-beta/`，v2 beta/preview 走 `releases/download/channel-v2-beta/` / `channel-v2-preview/`，nightly 走 `releases/download/nightly/`；对应官网目录为 `https://openbitfun.com/release` 加空路径、`/beta`、`/v2/beta`、`/v2/preview`、`/nightly`。v2 beta.6 是特殊迁移桥；发布还有旧 `latest.json` / `linux-binaries.json` 兼容 feed 与 Preview 晋升。非上游仓库已有按仓库 ID 分流，但桌面主备可指向同一 GitHub 地址，不能视为完整独立；v2 另有 fork 覆盖（`.github/workflows/desktop-package.yml:420-430,1360-1364,1507-1580,1603-1629`，`scripts/ci/desktop-release-env.mjs:18-40`）。
  - **现状：** `scripts/openbitfun-release-sync.sh:48-81,284-319,385-430,444-533` 从上游同步稳定、v1 beta、v2 beta 和 preview，重写产物/旁车 URL，核对镜像归档 SHA-256；脚本渠道列表没有 nightly。镜像摘要校验不能代替客户端验证发布者。
  - **最小改造：** 在 CI/构建层维护一份 JBots 发布配置（仓库、镜像、渠道标签、公开产物根、公钥），供两套构建和同步/生成脚本引用。首版只开放需要的 stable/beta，夜构只产物或单列渠道，不继承上游旧 feed、迁移桥/固定版本促销逻辑。保留不可变版本产物，先上传并验证完整性，再推进渠道指针；若首版没有镜像，明确只用自有主源。
  - **验收：** 逐份捕获渠道清单及重定向，确认只落到批准的 JBots 源/镜像和对应版本；stable 不接收 beta/nightly，补发不抢占稳定指针，镜像不完整不晋升。不让 dry-run 写正式 Release。

- [ ] **CLI/TUI：手动、自动、远程设备与安装渠道**
  - **现状：** 官方归档支持 Linux x86_64/ARM64、macOS Apple Silicon/Intel、Windows x86_64；CLI 自更新含手动、启动检查/后台安装和设备远程更新；Homebrew 交给 `brew upgrade`，开发构建不走归档替换。Linux 用 `linux-binaries-v1.json`，macOS/Windows 用 `cli-binaries-v1.json`；默认主备分别是上游 GitHub latest 和 `https://openbitfun.com/release/`。已有 `OPENBITFUN_CLI_LINUX_UPDATER_ENDPOINT` / `OPENBITFUN_CLI_UPDATER_ENDPOINT` 仅在 `peer_platform()` 读取，并把两源指向同一个值，不能迁移手动和启动检查（`src/apps/cli/src/self_update.rs:19-23,145-218,455-475,510-531`）。
  - **现状：** 优先取同版 GitHub 的校验旁车；下载包先验 SHA-256，再验 Minisign，编译变量 `OPENBITFUN_RELEASE_PUBKEY` 未设置则回落到内置官方公钥，并非仅验摘要。CLI 独立工作流、Linux 复用构建及桌面附带 CLI 都要核对签名与注入公钥是否一致；源码安装入口是分平台脚本，不等同下载更新器；Homebrew 通知另有配置（`src/apps/cli/src/self_update.rs:568-598,651-700,1157-1207`，`.github/workflows/cli-package.yml:301-317,366-369,484-503`，`.github/workflows/linux-binaries.yml:323-352`，`.github/workflows/desktop-package.yml:427-430,1348-1350`，`scripts/install-cli.mjs:7-28`，`scripts/cli/notify-homebrew.sh:1-8`）。
  - **最小改造：** 将平台源配置移到三个入口共有的解析层，显式区分主备；JBots 发布构建要求自己的公钥（不能默默采用内置官方公钥），所有构建、签名、分发入口复用同一发布配置。Homebrew 如纳入范围则切到自有 tap/formula；不纳入则关闭通知并明确更新方式。
  - **验收：** 三条入口、三种系统都检查请求地址；正确签名替换后重启成功，同源伪造摘要无法使错签/缺签通过；Homebrew 不被归档更新器覆盖。

- [ ] **离线下载与系统签名**
  - **现状：** `.sig` 是包的 Base64 封装 Minisign 签名；`minisign.pub` 可随 Release 发布，但应与预先可信公钥核对。手工校验文档示例仍指向 `github.com/GCWing/OpenBitFun`，与客户端默认主源不同。macOS 发布流程有 Developer ID 签名、公证/Gatekeeper 校验，Windows 有 Authenticode 签名/时间戳校验；它们不由 Minisign 替代（`scripts/sign-release-assets.sh:17-22,124-146`，`docs/verify-downloads.zh-CN.md:8-32,46-65`，`.github/workflows/desktop-package.yml:893-925`，`scripts/ci/verify-macos-signing.sh:40-56`，`scripts/ci/sign-windows.ps1:15-27`）。
  - **最小改造：** 换成 JBots 自有下载示例、可信公钥和平台发行身份；CI 通过受保护发布环境提供签名材料，仅提交公开信任锚；签名和系统校验不通过就不发布。为公钥轮换留重新安装或预先安装可信过渡版本的路径。
  - **验收：** 官方下载的安装包、归档和旁车可按文档独立核验；错钥、被修改的包和不满足发行政策的平台签名都挡在发布前。

- [ ] **移动端与浏览器：区分客户端更新和远端主机更新**
  - **现状：** iOS/Android 有独立打包脚本；iOS 有签名/描述文件可生成 IPA，无签名可产 App；Android 指定发行 keystore，否则用调试签名。打包脚本还列出 HarmonyOS HAP（不能据此认定已有上架）。本基线未见移动端应用内二进制更新 feed 或商店发布工作流，旧 1.x 移动应用在独立上游仓库（`scripts/package-mobile-nsh.mjs:4-14`，`src/apps/mobile-nsh/README.md:94-107`，`AGENTS.md:5`）。浏览器从设备或 `https://super.openbitfun.com/` 获 NSH 界面，`/b/` 和 `/cas/<sha256>` 按设备 manifest 校验内容哈希，不等同于发行者签名；远端设备更新仍归执行更新的主机，不是替换浏览器或移动客户端二进制（`docs/architecture/unified-client-architecture.md:102-104,149-152,549-565`，`src/apps/desktop/src/backend_protocol/native_commands/update.rs:310-327,366-427`）。
  - **最小改造：** 移动端用自己的应用标识、发行签名和平台认可渠道；首版不另造 OTA。浏览器切自有部署域和 OBP/CAS 路由，保留设备授权与完整性校验，不复用桌面 feed。
  - **验收：** 手机同一发行身份可升级，错签包不能覆盖；浏览器只取 JBots 设备的 bundle、拒绝哈希不符资源；发起远程升级不会改动控制端应用。

- [ ] **服务端与 Relay：发布 OCI，不混同客户端升级**
  - **现状：** `src/apps/server` 是已弃用的 Web 后端，按文档部署二进制与伴随资源；Relay 是另一组件，当前 Linux 发布工作流只验证构建 OCI（`push: false`）。Relay 默认 `ghcr.io/openbitfun/openbitfun-relay-server`，还保留 `ghcr.io/gcwing/openbitfun-relay-server` 和上游 GitHub Release 探测。脚本约定桌面部署传入经 Minisign 校验的描述符摘要，以 digest 拉取；设置强制摘要则缺摘要拒绝，手工默认可走标签（标签/摘要与发布者签名不是一回事）。有健康检查和回退（`src/apps/server/README.md:3-22`，`.github/workflows/linux-binaries.yml:417-444`，`src/apps/relay-server/release-download.sh:6-17,25-33,89-110,252-310,315-345`）。
  - **最小改造：** 为 Relay 定义自有镜像仓库和受保护的发布任务，生产发布传签过的版本/摘要描述符并强制固定摘要；禁止遗留 Registry、上游 GitHub 探测兜底，保留健康检查和回滚。已弃用 Web 后端不新增自更新承诺。
  - **验收：** 同一摘要能从批准的所有 Registry 路径拉取；错签、缺摘要及不匹配的镜像拒绝部署；健康失败回到上一个已验证版本，不漂移到上游镜像。
