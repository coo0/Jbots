# P0-03｜自建中转与各端接入清单

基线：独立仓库 `jbots-desktop`，`develop@d88e67b1c`。下文路径及行号相对该仓库根目录；仅审查本地 Git 跟踪内容。「验收」是后续改造的通过条件，不代表本次已实测。

## 一、部署边界

- [ ] **P0｜按 2.0 拓扑部署，不把旧 Relay 当作整套服务。**
  - **现状：** 同一 `openbitfun-relay-server` 二进制可运行旧 Relay 或 2.0 账号目录。2.0 的 `/directory/` 是设备目录（19750），`/mesh/v1/*` 是凭据签发器（19720），`/mesh/et/` 是 Link 中转节点（11011），`/obp/` 和 `/cas/` 是浏览器网关（19730），`/` 和 `/b/` 是启动器和 UI 引导；`/agent/`（19740）为独立云代理。旧 `remote.openbitfun.com` 不承载 2.0，`src/apps/server` 是已弃用的 Web 后端，不替代上述任一服务。参见 `deploy/super/README.md:3-23`、`src/apps/server/README.md:3-16`。
  - **最小改造：** 以 `deploy/super` 与 `deploy/easytier` 为模板，首期按需启用 2.0 目录、签发器、中转节点；需要浏览器再部署网关及同版本启动器（`package.json:83`），不默认带入云代理和 Pages。浏览器网关默认配置有云代理地址，明确置空停用；主机端也单独核对目录派生的 `/agent/api/v1/ensure`，不把云代理缺席视作连接成功。参见 `src/apps/relay-server/link-gateway/src/main.rs:48-79`、`src/crates/services/services-integrations/src/remote_connect/directory_session.rs:79-80`、`src/crates/services/services-integrations/src/remote_connect/directory_session.rs:247`。
  - **验收：** 2.0 各公开路径落到对应进程；未部署的功能有明确不可用状态；2.0 接入不访问 1.x 站点、不共享其数据库。仅起目录时，不宣称具备 Link 中转或浏览器控制。

- [ ] **P0｜明确启动默认值、数据目录和公开面。**
  - **现状：** 默认是 `relay` profile，监听 `0.0.0.0:9700`；`RELAY_PORT` 可改端口，`RELAY_LISTEN_ADDR` 后应用且非法即失败；缺 `RELAY_DB_PATH` 或 CORS 含 `*` 启动失败，旧模式资产目录默认在 `/tmp`。2.0 systemd 模板显式使用 `RELAY_PROFILE=directory`、`127.0.0.1:19750` 和独立库，但同时带了官方 Pages、CORS 和云代理注册配置。参见 `src/apps/relay-server/src/config.rs:43-122`、`src/apps/relay-server/src/main.rs:24-46`、`deploy/super/openbitfun-directory.service:12-40`。
  - **最小改造：** 自建模板用独立服务用户、持久卷和备份；后端监听回环，只公开 TLS 代理，配置自己的受信前置代理及精确浏览器来源，保留 WebSocket 升级和超时设置；目录反代剥离 `/directory/` 前缀并继续拒绝内部路由。首期禁用 Pages 时成组移除两个 Pages URL 及 Pages 资产配置（含容量和旧别名）；若启用则配独立内容与登录来源、持久资产目录。参见 `deploy/super/README.md:25-56`、`deploy/super/super.openbitfun.com.conf:88-90`、`deploy/super/super.openbitfun.com.conf:128-134`、`deploy/super/super.openbitfun.com.conf:183-235`、`src/apps/relay-server/src/config.rs:32-84`。
  - **验收：** 公网只可访问允许的域名与路径，目录内部接口不可达，错误来源不能使用网关；生产 Cookie 保持 Secure（`src/apps/relay-server/link-gateway/src/main.rs:92-94`）；禁用 Pages 的目录不挂载 Pages 路由；重启及备份恢复不丢目录身份和签发器密钥。

- [ ] **P0｜锁定交付物版本和签发器配置。**
  - **现状：** 旧 `deploy.sh` 默认拉上游镜像，只有显式源码构建才包含 fork 改动；`deploy/relay-v1` 是 1.x 版本化模板，不是 2.0 一键部署。签发器通过 `MESH_ISSUER_PEERS` 下发节点地址，节点使用与签发器匹配的公开验证材料；签发器密钥变更会改变设备网络。参见 `src/apps/relay-server/deploy.sh:103-128`、`deploy/relay-v1/README.md:12-36`、`deploy/easytier/README.md:71-102`。
  - **最小改造：** 从同一修订交付服务、启动器及客户端配置，固定产物版本，替换节点公开地址；签发器密钥单独备份，按最小权限分发必要配置，不为迁移随意轮换。
  - **验收：** 部署清单可追溯到源码修订；签发器公布的是自建 WSS 地址；备份恢复后既有账号仍进入原网络；不复用旧部署的容器名、库和资产目录。

## 二、各端配置入口与默认值

- [ ] **P0｜桌面/CLI：覆盖新目录路径，同时收口固定默认值的登录支路。**
  - **现状：** 共享默认服务源是 `https://super.openbitfun.com`，目录及兼容名 `DEFAULT_RELAY_URL` 均指向该源的 `/directory`。新目录会话支持 `OPENBITFUN_ACCOUNT_DIRECTORY_URL`，非法值会告警后回官方默认；桌面正常登录和历史迁移重登仍显式使用 `DEFAULT_RELAY_URL`，CLI 的共享 AccountRuntime 也在登录和无凭据恢复中用固定值，仅设置目录环境变量并不覆盖全部路径。参见 `src/crates/contracts/product-domains/src/account.rs:21-37`、`src/crates/services/services-integrations/src/remote_connect/directory_session.rs:46-74`、`src/apps/desktop/src/api/account_directory.rs:47-67`、`src/apps/desktop/src/api/remote_connect_api.rs:712-735`、`src/apps/desktop/src/api/remote_connect_api.rs:1396-1399`、`src/apps/cli/src/account.rs:43`、`src/crates/assembly/core/src/service/remote_connect/account_runtime.rs:466-483`、`src/crates/assembly/core/src/service/remote_connect/account_runtime.rs:619-635`。
  - **最小改造：** 由产品构建提供自建默认值，桌面和 CLI 的登录、恢复、目录访问用同一解析结果；自建配置显式错误时停止该功能而不是回官方。按目录隔离会话；换源要求重新验证，不向新源发送旧源会话凭据，也不因失败删除存量记录。不恢复用户手填 Relay URL。参见 `src/apps/relay-server/README.md:48-60`。
  - **验收：** 全新登录、兼容迁移、无目录凭据的恢复、桌面重启、CLI 守护进程重启及目录续期均命中预期环境；填错或无法访问时能定位错误，且不连接官方目录；CLI 远控开关仍有效（`src/apps/cli/README.md:399-432`）。

- [ ] **P0｜移动端和 Link：分清独立的目录、身份、签发器入口。**
  - **现状：** 移动原生适配层用 `OPENBITFUN_DIRECTORY_URL`（不是桌面/CLI 的变量名）、`OPENBITFUN_ACCOUNT_API_URL`；默认目录同上，身份默认 `https://auth.openbitfun.com/api/v1`。各原生端共享 Link 的 `OPENBITFUN_MESH_API_URL`（默认 `https://super.openbitfun.com`，不是 `/directory`）；`OPENBITFUN_MESH=off|0` 停用 Link，`OPENBITFUN_MESH_DISABLE_P2P=1` 用于仅中转验收。参见 `src/apps/mobile-nsh/native/src/account.rs:21-22`、`src/apps/mobile-nsh/native/src/controller.rs:103-110`、`src/apps/mobile-nsh/README.md:151-152`、`src/crates/services/link/src/credentials.rs:15-17`、`src/crates/services/link/src/session.rs:87-114`。
  - **最小改造：** 自建构建统一注入目录、身份和签发器默认值，保留既有开发变量，不依赖手机系统环境变量给发行版配站；签发器与下发的节点地址都指向同一部署。
  - **验收：** iOS/Android 的发行包无需额外注入变量即可接入自建服务；禁用 P2P 后仍可通过自建节点远控；禁用 Link 后不回退旧 Relay。

- [ ] **P0｜浏览器：入口二维码和网关同源配置一起迁移。**
  - **现状：** 桌面显示、复制、打开及二维码都使用固定 `WEB_CONTROLLER_URL=https://super.openbitfun.com/`；启动器默认按页面地址解析 `/obp/api/v1`、`/obp`；网关另有目录、身份、节点和 Origin 参数，默认允许官方站点。参见 `src/nsh-ui/src/phoneStore.ts:1-19`、`src/nsh-ui/src/scenes/UseOnPhonePanel.tsx:60-103`、`src/nsh-ui/web/launcher.js:1090-1091`、`src/apps/relay-server/link-gateway/src/main.rs:35-79`。
  - **最小改造：** 让产品后端/构建提供浏览器入口，UI 只渲染同一值；保持启动器及 `/obp/`、`/cas/`、`/b/` 同源，更新网关来源和上游配置，不把旧静态 mobile-web 包当 2.0 启动器。
  - **验收：** 扫码、复制、点击均到自建域名；浏览器能认证、列设备、加载目标 UI 包并建立 OBP 连接；错误来源、退出后会话和不可用目标均得到明确拒绝或提示。路由证据见 `src/apps/relay-server/link-gateway/src/app.rs:450-463`。

- [ ] **P0｜身份权威单独决策，不能靠客户端换 URL 完成独立部署。**
  - **现状：** 桌面/CLI 身份 API 默认官方，可用 `OPENBITFUN_ACCOUNT_API_URL`（兼容旧市场变量）覆盖；浏览器网关用 `LINK_GATEWAY_AUTH_URL`；目录和签发器共用默认固定的官方 `/api/v1/me` 验证器。若保留官方身份，自建的是目录、网络和网关，登录仍依赖官方身份服务。参见 `src/crates/services/services-integrations/src/account_identity/mod.rs:22`、`src/crates/services/services-integrations/src/account_identity/mod.rs:223`、`src/apps/relay-server/link-gateway/src/main.rs:65-71`、`src/crates/services/relay-service/src/identity.rs:12`、`src/crates/services/relay-service/src/identity.rs:176`、`src/crates/services/relay-service/src/routes/auth.rs:222`、`src/crates/services/relay-service/src/mesh_issuer.rs:176`。
  - **最小改造：** 可先保留官方身份并明示外部依赖；若要求独立，统一修改服务端可信验证源和各端身份 API，配套共享身份服务的 OAuth 回调和/或邮件发送，不接受由请求指定的验证源。参见 `src/apps/relay-server/README.md:61-70`、`deploy/miniapp-market/market.env.example:3-8`。
  - **验收：** 同一身份在客户端、目录、签发器和网关一致识别；非预期权威签发的凭据不得被接受，权威不可达时明确失败；独立档在登录、刷新、回调和连接期间均不依赖官方身份端点。

## 三、配对、连接与隐私验收

- [ ] **P0｜用同账号加入网络，不恢复旧设备配对。**
  - **现状：** Desktop/CLI 是执行端，手机与浏览器是控制端。以同登录方式、同账号完成身份登录，设备在目录登记公钥、读取同账号设备信息；原生端经 Link 直连或中转，浏览器经网关接入目标 OBP。目录不是会话数据传输层；服务可见账号、设备、公钥和路由元数据。旧 LAN 9700、邀请二维码及匿名房间已退役；当前手机入口码只是网址。参见 `src/apps/relay-server/README.md:3-8`、`src/apps/relay-server/README.md:20-44`、`src/apps/mobile-nsh/README.md:22-32`、`src/apps/desktop/src/mesh/mod.rs:336`、`src/apps/desktop/src/mesh/mod.rs:616`、`src/nsh-ui/src/scenes/UseOnPhonePanel.tsx:103`。
  - **最小改造：** 保持既有设备鉴权和端到端保护，不新增配对协议；诊断分别报告身份登录、目录注册、Link 入网和 OBP 连接状态，确保目标离线不回退执行本机操作。
  - **验收：** 同账号桌面/CLI 主机分别可由手机和浏览器控制；异账号设备不可见、不可连；覆盖同网直连、跨网强制中转、主机停用远控、目标离线、断线重连。会话与工作区仍由归属主机提供，目录与中转不成为工作区存储。

- [ ] **P1｜机器人配对与工作区接入不并入中转配置。**
  - **现状：** IM 机器人先要求账号，再使用独立配对码授权聊天路由；微信扫码取得通道凭据，不等于聊天已配对。机器人远控走 Link 而非旧 Relay；SSH/Docker 工作区配置与账号登录独立。参见 `src/apps/desktop/src/api/remote_connect_api.rs:969-979`、`src/apps/cli/README.md:442-457`、`src/crates/assembly/core/src/service/remote_connect/bot/pairing_gate.rs:3-6`、`AGENTS.md:156`、`src/apps/relay-server/README.md:46`。
  - **最小改造：** 维持机器人与工作区原有配置入口；自建登录与节点变更只作用于其所依赖的同账号远控路径，不将机器人配对码或 SSH 配置传播到目录端点配置。
  - **验收：** 未授权聊天不能路由；已配对聊天使用预期 Link 网络；单独的 SSH/Docker 工作区使用不要求启动自建目录。

本次仅静态审查，未读用户数据、未联网、未运行服务、未提交；上述连接和部署验收均待隔离环境执行。
