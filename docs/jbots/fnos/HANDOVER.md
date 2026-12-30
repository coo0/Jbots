# 飞牛交接 · P0-06H

## 2.0.7 整合测试 · 运行中停用但端口仍占用

`cmd/main` 按同一对 Link 与中继的 PID 和启动时间监看 TCP 与网关套接字。每 4 秒检查，异常 1 秒后在生命周期锁下复核，确认异常后清理并恢复一次；恢复后 60 秒内再失败则停止两端，避免反复重启。手动停止、升级换代后旧监看退出。状态查询在锁忙或只剩一个进程时返回 1，不将部分运行报为已停。恢复记录位于包私有目录 `watch.log`。

源码和成品 FPK 生命周期夹具通过，覆盖两端分别退出、短期重复失败释放监听、手动停止不复活、锁竞争及原升级场景。另用解包后的真实二进制在 Ubuntu 回环环境验证 Link 退出后恢复、手动停止及双端口释放。尚无用户 NAS 故障日志，需在飞牛实机核对长时间运行、应用中心状态及停服后端口释放。未部署或发布。

## P0-08F · 停服后覆盖升级

升级前核对 PID、启动时间与实际可执行文件，记录运行意图并停服后校验快照。升级回调兼容应用中心提前启动新版服务的顺序，只认可接管预期监听的包进程；其余真实残留会显示组件和 PID。手动停服不主动恢复，回调可重复执行。恢复仅生成副本，不覆盖数据库。

本地生命周期测试覆盖两种回调顺序、陈旧 PID 与遗留进程。尚未定位用户 NAS 的实际报错阶段；若飞牛在替换前运行旧包的 `upgrade_init` 并中止，新包的回调尚无机会执行。保留数据和旧 FPK，不以强杀或清空数据绕过检查。

## P0-09 · 飞牛统一网关

2.0.1 自动启动版已完成本地安装、升级恢复和停止状态验证，真机待验。本地固定输出 JBots-Server.fpk，云端仍带版本。旧 2.0.17 已撤下。

- 管理台打开时经管理员网关 `POST updates/check` 查询 GitHub 公开发行，含预发布，仅匹配同版本且上传完成的 x86_64 FPK。服务进程缓存成功结果 24 小时，重启后首次打开重新检查；手动检查绕过缓存。未发现新版或失败时在版本旁提示 5 秒，有新版则常驻红色下载按钮。飞牛不再读取签名目录或提供 FPK 下载接口；管理员从对应 Release 获取 FPK，通过飞牛应用中心升级。
- 本轮定向通过：管理服务 10、网关与中转 6、前端 14、打包脚本契约 1；Vue 类型检查和生产构建、多语言和主题审计通过。核心边界检查仍有此前 4 项失败。已核实 GitHub 公开发行元数据，不代表 NAS 实际联网成功。本轮未生成 FPK。
- 注意：本地临时 2.0.1 网关测试包版本低于公开 2.0.17，但后者不含新网关，不能作为网关升级测试目标。新包使用统一版本源，待真机验证管理台跳转和应用中心升级。

- 保留 `jbots-relay.admin`，按[官方统一网关](https://developer.fnnas.com/docs/core-concepts/gateway-registration/)注册 iframe。`cmd/main` 以包用户运行 `init-gateway` 和 `serve --nas-socket`，本地 `/healthz` 仅检查进程。管理页、资源及更新等 API 统一要求飞牛管理员，POST 另验同源和自定义头。禁止改为信任普通 TCP 身份头。
- 旧双行配置沿用第二行中转端口，历史单行沿用 `19730`，新配置只存 `relay_port`。迁移只重新保护仍可恢复的旧密码，不修改登录材料和既有设备。迁移后或首次写新密码后，数据库版本升为 3；恢复须用成套旧备份。见[安装与回退](../SERVER-SETUP.md)。
- 真机验收：确认系统版本支持网关、安装目录可由包用户创建私有 Socket、飞牛可访问且正确传递 Host 和唯一身份头。覆盖 HTTP/HTTPS、普通用户拒绝、管理员切换和失效、旧版保留升级与改端口、旧密码迁移及桌面/安卓重连。若不兼容应保留日志，不开放管理端口或放宽 Socket 权限。


[P0-08D](../P0-08.md)｜管理员可请求已验 FPK，应用中心手动升级。先另存旧 FPK 与独立状态备份；升级钩子生成本地快照，停服后 recover-copy 仅生成副本，不覆盖现有数据库。 本地定向验证，未在真实设备升级。

[P0-08C](../P0-08.md)｜仅管理端登录后可手动检查 FPK，更新接口不对中转端口开放。路由测试、Vue 类型检查通过，未部署 NAS。目录默认关闭，不执行安装。

## 盘点范围

H1/H2 历史基线：`develop` 上对照 OpenBitFun 初始基线 `d88e67b1c` 与 `cbc9645c1`，另查当时工作树；基线不是实时上游。H3–H8 已获授权。下文映射本次读取时已落盘的工作树，包含未提交迁移，不表示已合入、构建或验收。总状态见[总交接](../HANDOVER.md)，协议背景见[设备目录](../DEVICE-DIRECTORY.md)。

## 专属代码与构建

以下路径相对仓库根；“专属”不等于当前已集中在一个目录。

| 归属 | 现有路径、代表符号与职责 |
|---|---|
| 套件 | `products/jbots/fnos/{manifest,app,cmd,config,wizard}`：套件 ID `jbots-relay`，版本 `2.0.16`，`platform=x86`（包内 x86_64），最低 fnOS `1.2.1200`；`cmd/main` 的 `start_service`、`uninstall_state` 管双进程与数据生命周期。 |
| 启动宿主 | `src/apps/relay-server/src/bin/{jbots-relay.rs,jbots_relay/nas_tls.rs}`：`main` 装配管理 HTTP、原生入网及中转；复用 `src/apps/relay-server/link-node` 提供 Link 流量节点。只转发与管理账号、绑定、设备，不运行 AI 或承接会话数据。 |
| 服务 | `src/crates/services/relay-service/src/` 下 `jbots.rs` 保留门面；`jbots/{bootstrap,http}.rs` 保留启动认证与账号路由，`jbots/account/{enrollment,revocations}.rs` 管登记和撤销，`jbots/devices/{management,projection,remove}.rs` 管目录、投影与移除，`jbots/storage/store.rs` 提供 `save_binding` 等存储操作。`jbots/admin/mod.rs::nas_router` 提供管理员接口，`jbots/router/mod.rs::build_nas_router` 组合账号、目录、签发及 Link 接入；`jbots/router/link.rs::commit_revocation` 联动定向断开。`lib.rs` 保留 `jbots_admin`、`build_nas_router` 等原导出。 |
| 管理台 | `src/apps/relay-server/jbots-admin/` 仍是独立 Vue/Vite 项目：`main.ts` 挂载 `App.vue`；`views/{LoginView,AccountsView}.vue` 拆分登录和账号展示，`components/{AdminDialog,DeviceRow,DeviceStatus}.vue` 承载弹窗与设备行；`api/index.ts`、`utils/{deviceDisplay,display}.ts`、`styles/style.css` 分别承载接口、展示和样式。`deviceDisplay.test.mjs` 改为引用 `src/utils/deviceDisplay.ts`，不与 NSH 共享渲染。 |
| 打包与 CI | 实现迁至 `scripts/jbots/fnos/{package-fnos.sh,test-fnos-lifecycle.sh}`；旧 `scripts/jbots/` 同名脚本转发，`.github/workflows/jbots-fnos.yml` 仍走兼容入口。`build.mjs` 和 `limits.mjs` 仍为共享入口，限额公用逻辑在 `shared/limits.mjs`；产品图标、Cargo 清单/锁文件和版本装配有共享消费者。包内保留仓库许可、第三方声明及 EasyTier 许可。 |

## 混改共享与上游接入点

- **中转服务负责人**：`relay-service/src/{identity.rs,routes/auth.rs,routes/devices.rs,mesh_issuer.rs,lib.rs}` 仍是共享入口。`IdentityVerifier::Groups` 和 `routes/auth.rs` 的 `register`/`associate` 调用接本地绑定；`list_devices` 按视图分流至 `jbots/devices/management.rs::management_devices`，`DeviceListEntry` 有可选状态字段；签发复用共享 Mesh issuer。宿主 `src/apps/relay-server/src/{issuer_key.rs,bin/mesh_issuer.rs}` 复用密钥加载。同步时保留默认身份验证、旧目录路由、授权与数据隔离，不用整文件覆盖专属分支。
- **跨端目录契约由服务端接口负责人统一维护，桌面和安卓各自回归**：`services-integrations/src/{account_identity/jbots/,remote_connect/jbots/}` 收拢绑定与目录差异；共享 `remote_connect/account.rs` 保留 `DeviceInfo` 和 `AccountClient`，`jbots/devices.rs` 实现 `watch_nas_enrollments`。桌面 `src/apps/desktop/src/jbots/` 接专属登录、设备和权限，`api/account_directory.rs`、`mesh/`、`fleet/` 保留接入；安卓由 `src/apps/mobile-nsh/native/src/jbots/{nas,nas_session,directory}.rs` 消费同一服务。`src/crates/contracts/product-domains/src/jbots/device_group.rs` 的组账号判定从 `account.rs` 重导出，不代表已经统一三端全部目录 DTO。NSH 共享设置、设备状态和控制器仅做各端展示和交互。
- **传输由 Link/OBP 负责人维护**：`services-core/src/tls_provider/nas.rs::NasEndpoint`、`link/src/{issuer,session,node}.rs` 接入绑定的 NAS；`src/crates/adapters/obp/src/server/{mod,mesh,connection,e2e}.rs` 复用入站门禁及定向撤销。`third_party/easytier/OPENBITFUN-PATCH.md` 第 17 条记录 `create_instance_with_pinned_wss` 及 WebSocket 两处接入；同步须核对未启用 NAS 的默认路径、凭据作用域及许可，不放宽验证、不回退上游，也不重放已派发但结果未知的 Mesh RPC。

## 协议、升级与运维风险

- `GET /directory/api/devices?view=management` 用响应头 `x-jbots-device-directory: 1` 标记同组有效绑定清单；无能力头按旧目录处理。认证请求头 `x-jbots-device-form-factor: phone|tablet` 只更新自身移动绑定；可选 `device_form_factor` 缺失不猜。显示名优先非空别名，`PATCH` 的 `device_alias: null` 清空；按稳定目录设备 ID 关联，不混用管理员登记 ID。
- 目录在线指最近 180 秒认证轮询，不等于 Link 可达或已允许远控。电脑离线权限只代表上次上报，未知不当作允许；移动设备不显示远控盾牌。控制候选仍须明确在线、允许、兼容且 Link 可达；禁控不等于撤销。桌面复用 `GET /directory/api/enrollment-revocations?revision=…` 分代处理明确撤销；NAS 失联时不能承诺直连端立即断开。改密保留已绑定设备，删除账号只影响该组。
- 2.0.17 管理台默认 `35731`，P0-09 改为飞牛桌面统一网关；对外只允许 `35730` 中转端口做原始 TCP 透传，不暴露内部节点。升级前停服完整备份 `/var/apps/jbots-relay/var/state`，不要单独重置证书或用卸载替代升级；升级和默认卸载保留数据，仅显式选择清理才删除。详见[服务器搭建](../SERVER-SETUP.md)。

## H3–H8 构建与验证入口

阶段验证及结论统一见 [P0-06H](../P0-06H.md)，由主文档维护；下表只列飞牛相关入口和检查点，不代表已执行或通过。

| 阶段 | 入口与检查点 |
|---|---|
| H3 构建归拢 | Linux x86_64 先跑 `node scripts/jbots/build.mjs check`，再以 fnpack 1.3.4 执行 `FNPACK=/绝对路径/fnpack node scripts/jbots/build.mjs fnos`。本地走双核、7/8 GiB、无交换、Cargo/CMake 单任务限额和跨工作树互斥（抢锁失败返回 75）。核对兼容脚本、CI 引用、`products/jbots/fnos/manifest` 与输出 `dist/jbots/fnos/JBots-Server-2.0.16-x86_64-debug.fpk` 及 `.sha256`。`release collect` 目前收集桌面包，不替代飞牛 FPK 的构建或草稿入口。 |
| H4–H5 展示与分端 | 共享 NSH 展示见 `src/nsh-ui/src/jbots/shared/components/JBotsDeviceStatus.tsx`，桌面与手机页各在 `src/nsh-ui/src/jbots/{desktop,mobile}/settings/`。与 Vue 按同一协议用例核对四种在线/权限组合、未知权限、移动形态和旧字段回退；管理清单不能用于拨号。 |
| H6 飞牛服务与管理台 | Rust 从 `cargo test --locked -p openbitfun-relay-service --lib jbots_router::tests` 开始；按归属改用 `jbots_admin::tests`、`jbots::tests`，模块过滤名不随物理路径改变。管理台运行 `npm run build`（在其目录，含类型检查）及 `node --test src/apps/relay-server/jbots-admin/deviceDisplay.test.mjs`（仓库根）。包生命周期用 `bash scripts/jbots/fnos/test-fnos-lifecycle.sh <FPK路径>`，旧入口可用；仅模拟钩子，不操作 NAS。 |
| H7 客户端后端与契约 | 从组账号判定、目录客户端及桌面/移动桥接回归，核对旧载荷、无能力头回退、同组隔离、禁控与明确撤销；保留现有接口导出，不把桌面运行时拉入飞牛。 |
| H8 独立回归 | 对新 FPK 单独核对来源、摘要、清单、两个 x86_64 ELF、管理页及许可；模拟生命周期与真机升级保留数据分记。联测旧绑定、混版本和指定 Link 路径；单独记录上游默认行为、回退以及远程场景实际覆盖。P0-09 才做上游同步演练。 |

## 迁移前验证与发布记录

- **本地**：2.0.16 管理台 6 项定向用例、类型、包内容及生命周期检查通过；本地未签名 FPK SHA-256 为 `b8d94f8cf5aef2a09886fb8fb4e7816460d6a54f1771fe60c713619c81b87061`，不是 CI 包摘要，也不是迁移后包的证据。
- **实机**：用户确认 Ubuntu 桌面 2.0.0 + 飞牛 Server 2.0.16 + 安卓构建 15 五项联测通过；明细见[总交接](../HANDOVER.md)，不把旧版 2.0.13 的十项混入新版证据。2.0.16 管理台常显设备详情，首行图标、名称、状态和移除按钮居中对齐。该联测不代表已覆盖强制中转、远程工作区、独立 Fleet/IM 路由或脱机派发。
- **CI 与发布**：此前已核实 `06f22d1b4` 飞牛 CI 成功，发行草稿未发布。当前工作流在 `develop` 手动触发或工作流文件更新时构建，校验摘要、清单、ELF、管理页与生命周期后上传 Actions 附件；不再独立写草稿。升级时同步 `products/jbots/fnos/manifest` 与 `products/jbots/release.jsonc` 的 `fnos`，按 [P0-06I](../P0-06I.md) 统一归集。构建成功不等于草稿附件已核验，本次未查询 GitHub。

## 同步与回退检查点

1. 按[上游同步规则](../UPSTREAM-SYNC.md)在隔离工作树记录迁移前后及目标上游提交；上游只读，不整文件覆盖共享路由、身份校验、Link/OBP 门禁或 Cargo 特性。飞牛窗口维护专属目录，共享接口负责人协调协议和 CI；先核对默认产品、旧接口导出、许可证及包内路径。
2. 构建、Rust、Vue 或契约验证失败时停止该步，区分纯移动与行为修改；只回退相应迁移及其调用引用，保留旧脚本、Rust 导出和既有资产，不重置共享工作树。已共享变更走独立回退。历史草稿附件核对见[总交接](../HANDOVER.md)，不用旧工作流覆盖，未经许可不推送、不部署、不发布。
3. 真机升级前保留已验旧包及停服全量状态备份；若升级失败，保留日志与现状，先核对旧包能否读取现有状态，再决定受控回退。不要为恢复而卸载清理、重置凭据或覆盖唯一数据副本。优先补旧绑定、混版本、指定中转与断网恢复、升级保留数据的证据。

H8 本地重新构建 2.0.16 x86_64 未签名 FPK，管理台、服务定向用例和生命周期脚本通过。未部署到飞牛，详见[本轮检查](../P0-06H.md#本轮检查)。
