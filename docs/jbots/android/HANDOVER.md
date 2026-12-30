# JBots Android 交接 · P0-06H

[P0-10 同步树](../UPSTREAM-SYNC.md)｜显式登出先密封保存无账号的 `cleanupPending`，旧记录缺省为否；清理未完成须在重绑前重试。原生定向 29 项通过，真实 NAS 1 项跳过。待真机验证 Keystore 异常、磁盘满、强停重启和管理端撤销。完全无法持久化且旧绑定未删除时仍可能恢复，不得将登录页显示当作撤销成功。

[P0-08D](../P0-08.md)｜仅受信任测试渠道显式授权时才走 PackageInstaller。须验证原签名、用户取消、未知来源权限和进程终止后的同签覆盖。 本地定向验证，未在真实设备升级。

[P0-08C](../P0-08.md)｜关于页通过本机原生桥检查，不要求登录。ARM64 编译、桥接注册及界面模拟通过，未打包或真机验证。目录默认关闭，不执行安装。

## 基线与现状

**[P0-06I](../P0-06I.md)**：安卓独立工作流保留，另可由总入口调用。改 `products/jbots/mobile/android.json` 时同步 `products/jbots/release.jsonc` 的 `android` 和 `build`，正式升级递增构建号，`android-build.txt` 仅触发。签名环境 `jbots-android-signing` 不变，统一归集仅取签名整包，再校验证书、版本与对齐。未改安卓业务或重签。

- `develop`：上游初始基线 `d88e67b1c`，H1 盘点截止 `cbc9645c1`；H3–H8 下文按当前未提交迁移工作树记录，不是验收结论。接手先看[开发入口](../README.md)、[总交接](../HANDOVER.md)、[开发与测试](../DEVELOPMENT.md)、[上游同步规则](../UPSTREAM-SYNC.md)及[移动宿主说明](../../../src/apps/mobile-nsh/README.md)；各阶段验证清单以 [P0-06H 总方案](../P0-06H.md) 为准。
- **真机证据**：用户已确认 Ubuntu 桌面 2.0.0 + 飞牛 JBots Server 2.0.16 + Android 构建 15 的五项验收通过；五项明细见[总交接](../HANDOVER.md)。构建 15 为本地 ARM64 调试整包，`com.jbots.mobile` 2.0.0，历史记录 SHA-256 `8ea79b2a7bfa8d4552d0823b38466e88220d69346c617aa561996efa1e800da3`。此前飞牛 2.0.13 / Android 构建 14 的十项联调是独立记录。
- **提交不等于产物**：`06f22d1b4` 落地飞牛 2.0.16 及桌面目录；`9396f0f87` 增加手动安卓打包、独立签名；`1320e32c9` 提交移动实现并增加 `develop` 触发；`df8788ec8` 把设备页分流修到共享 NSH 源目录；`cbc9645c1` 增加 CI 临时类型适配。当前 `android.json` 的构建号是 **16**；`android-build.txt` 的 `16.1 → 16.2 → 16.3` 是触发标记，不是三个 APK 版本。无后续 CI 成功、产物可用、签名连续性或真机覆盖升级结论。

## H1 · 已提交差异与上游接入点（`cbc9645c1` 历史路径）

| 归类 | 文件、代表符号与同步检查点 |
|---|---|
| JBots 安卓独立构建 | `products/jbots/mobile/{android.json,android-build.txt}`、`scripts/jbots/{android.mjs,android-sign.mjs,android.test.mjs}`、`.github/workflows/jbots-android.yml`。`androidManifest` 复用宿主清单和产品图标；临时同层工程启用 `jbots`、注入品牌，保留原版清单及安装标识。共享 `build.mjs::plan`、`package-mobile-nsh.mjs::mobilePackageCommand` 和 `sync-nsh-vendor-assets.mjs::syncVendorAssets` 只加构建入口或可选参数，复查默认宿主、相对路径及生成资产。 |
| JBots 安卓专属实现 | `src/apps/mobile-nsh/native/src/nas.rs::join` 做 JB02 绑定；`controller/nas_session.rs` 的 `bind_nas`、`nas_inventory`、`rename_nas` 做绑定、管理清单和本机别名；`android_alert.rs::show` 接系统通知。`src/nsh-ui/src/ui/phone/{NasConnectionsPage,NasDirectory,PhoneAlertViews}.tsx`、`phoneAlert{Events,Route,s}.ts` 与 `controller/nasPresentation.tsx` 做连接页、状态与通知。通知复用事件和待办快照，按绑定、设备及会话隔离回执；无离线推送或常驻服务。 |
| 移动宿主原有文件混改 | `src/apps/mobile-nsh/native/{Cargo.toml,Cargo.lock,src/lib.rs}` 接 `jbots` 特性及 `is_nas_mode` 等原生桥；`account.rs::Directory::management_devices`、`device.rs::form_factor`、`keystore.rs::NasStore` 与 `keystore_android.rs::nas_store`、`controller.rs::control_target` 与 `obp.rs` 接目录、Keystore、目标复核及 OBP。`src/{nativeController,mobileShell}.ts`（相对宿主）把原生能力投影到 `ControllerPort`、`WindowShell`。保留原版登录代码和非 JBots 平台默认行为，不把移动宿主变成 Agent 后端。 |
| NSH 跨端共享混改 | `src/nsh-ui/App.tsx`、`src/scenes/{SettingsScene,JBotsConnectionsPage,AccountDevicesPage,JBotsDeviceStatus}.tsx` 接设置分流及设备状态；`JBotsConnectionsPage` 通过 `controllerPort()?.bindNas` 进入安卓专属页，不能仅按窗口宽度判断。`src/controller/{ControllerShell,controllerPort,controllerStore}` 接绑定、目录刷新和切换，代表符号 `bindControllerNas`、`refreshNasInventory`、`nasAllowsTarget`；`bridge.ts::phoneAlertShell`、`windowShell.ts` 接系统能力。`i18n.ts`、三语 `locales/`、会话/文件/SSH/图表、侧栏及 `state.ts` 有移动文案、错误和交互混改；同步时逐块复核，不能整文件选边。 |
| 共享服务与协议 | `src/crates/services/link/src/{session,issuer,node}.rs`、`services-core/src/tls_provider/nas.rs` 和 `third_party/easytier/` 接固定证书签发与 WSS；`AccountSession::pinned_nas`、`allow_file_cache` 让移动端显式提供绑定并禁止额外明文缓存。飞牛 `relay-service/src/routes/devices.rs` 提供管理投影，`relay-service/src/jbots/` 管认证、投影和撤销；桌面 `src/apps/desktop/src/api/account_directory.rs` 消费同一契约。复用 Link、OBP、Fleet 的路由、授权及游标；手机不运行 Agent、不接收模型密钥、不回退上游服务或旧 Relay。 |

**关键契约与风险**

- 管理用 `GET /directory/api/devices?view=management`；响应头 `x-jbots-device-directory: 1` 表示同组有效绑定的全量清单，按 `device_id` 去重。无头或不识别时只按旧电脑目录加本机展示并提示，不断言同组没有其他手机。认证请求头 `x-jbots-device-form-factor: phone|tablet` 仅报告自身；识别不到就用通用移动图标，不从名称猜。别名优先，`PATCH /directory/api/devices/{device_id}` 用显式 `device_alias: null` 清空。
- 管理显示与控制选择分离。目录在线表示最近 180 秒内有认证轮询，不代表 Link 可达；离线权限仅是历史值，未知不能视为允许。只连接明确在线、允许远控、协议兼容且有 Link 路由的电脑，连接、重拨和历史/通知恢复都要复核；目标端最终裁决。断网不等于撤销，不把旧会话或结果未知的写操作改投或重放。
- 新绑定缺省端口 `35730`，优先保留显式端口；飞牛内网管理端口不是客户端入口。保持同一绑定的签发、中转和证书固定；切换绑定丢弃旧结果。Keystore 失败不回退明文，旧记录不可读不自动清除；保留显式确认和恢复路径。应用签名、飞牛证书、目标设备身份分别校验。

## H2 · 分工与工作树状态

- 安卓窗口负责本端构建、桥接、手机 UI 和真机证据；桌面/飞牛窗口负责权限、目录接口和对应发行包；共享 NSH、Link/OBP、契约、通用构建先约定单写负责人。
- `cbc9645c1` 曾在一次性构建机用 `sed` 删除共享 `AccountDevicesPage.tsx` 调用 `openRenameDevice` 的第三参，因为干净提交里的函数仍只有两参。**当前工作树已移除该 CI 临时步骤**，源码改为 `openRenameDevice(..., allowClear = false)`，只有需要清空别名的桌面入口传第三参；安卓仍走原生 `rename_nas`。同步或回退须成组处理函数签名、调用与工作流，不能只恢复其中一项。迁移文件和测试转发入口目前仍含未跟踪文件，不能当作干净提交已具备。

## H3–H8 · 当前迁移入口、同步与回退

| 阶段 | 当前入口 | 同步与回退检查点 |
|---|---|---|
| H3 构建分组 | `scripts/jbots/android/{android.mjs,android-sign.mjs,android.test.mjs}` 是实现；原路径仍转发，`scripts/jbots/limits.mjs` 启动限额和共享 `flock`（冲突退出 75），共用实现位于 `scripts/jbots/shared/limits.mjs`。产品配置及触发标记仍在 `products/jbots/mobile/`，工作流和 `dist/jbots/android/` 均保留。 | 成组检查旧入口、相对路径、临时宿主、资产注入、版本和签名；回退不能只撤目录实现而留下转发文件，不换签，不拿候选 APK 当升级包。 |
| H4 共享展示 | `src/nsh-ui/src/jbots/shared/{components,devices,entry,locales,product}/` 承载状态图标、别名展示、设置分流、三语词条和品牌；原 `scenes/`、品牌与本机名称入口转发，通用 `locales/` 合入产品词条。 | 一起检查原导出、键与占位符和主题；不把权限判断搬进展示层，不因样式迁移改变未知权限或移动设备状态。共享用例在 `src/nsh-ui/test/jbots/shared/`，原测试入口仍在。 |
| H5 安卓页面 | `src/nsh-ui/src/jbots/mobile/{account,controller,settings,notifications}/` 分别放 `NasSignInOrRecovery`、`createNasInventory`、设备连接和通知；`ControllerShell`、`controllerStore` 保留公共入口，旧 `ui/phone/` 与 `nasPresentation.tsx` 转发。手机测试实现迁入 `src/nsh-ui/test/jbots/mobile/`。 | 同步按 `bindNas` 能力分流，不按屏宽或布局；回退时成组恢复入口、实现和测试。待覆盖手机/平板横竖屏、默认产品登录、三端状态及通知目标归属。 |
| H6 飞牛配套 | 目录路由仍从 `relay-service/src/routes/devices.rs` 进入，专属管理投影移到同 crate 的 `src/jbots/devices/management.rs`；管理台拆到 `src/apps/relay-server/jbots-admin/src/{views,components,api,utils,styles}/`。 | 与飞牛负责人核对全量管理与可控主机分离、能力头、形态、别名和撤销；验证旧服务端/旧绑定，不通过卸载、清库或重绑来回退。 |
| H7 原生与契约 | `src/apps/mobile-nsh/native/src/jbots/{nas,nas_session,directory,form_factor,nas_store,android_store,android_alert}.rs` 承载产品差异；`lib.rs`、账号、设备、控制器和存储保留接入点，`nativeController.ts` / `mobileShell.ts` 仍接桥。共享设备组标识移到 `product-domains/src/jbots/device_group.rs`，原 `account` 导出保留；共享服务差异另在 `services-integrations/src/{account_identity,remote_connect}/jbots/`。 | 先查移动独立 Cargo 清单、特性门禁、公共导出和新路径；保留旧载荷、密封记录、证书固定、目录权限和 OBP/Fleet 语义。原生实现与模块声明成组回退，不移动运行时所有权或引入桌面后端。 |
| H8 构建与回归 | 后续按 [P0-06H 验证清单](../P0-06H.md) 在干净检出串行跑定向检查、独立打包和签名校验；下节是安卓入口。 | P0-09 才做实际同步：上游仅拉取，在隔离工作树逐块检查共享接入点，保留上游默认行为及许可。按迁移单元回退，保留旧入口、已知可用产物和用户数据，不重置共享工作树；源码回退不等于允许降装 APK。 |

## 安卓构建与定向入口

- **H8 本地证据**：构建 16 ARM64 完整 APK，签名与备份相同，16 KiB 对齐通过。原生 28 项、手机与平板横竖屏模拟通过，未操作真机。详见[本轮检查](../P0-06H.md#本轮检查)。

- **本地入口**：Linux x86_64，先 `node scripts/jbots/build.mjs check`，再按授权执行 `node scripts/jbots/build.mjs android`。使用隔离 JDK 17、Rust ARM64 目标、SDK 35、Build Tools 35.0.0、NDK r27c 和仓库 NSH；双核、7/8 GiB、禁交换、Cargo/CMake 单任务，限额失败就停止，受限构建串行。输出 `dist/jbots/android/JBots-2.0.0-android-arm64-v8a-debug.apk` 与 `.sha256`，文件名不含构建号；升级前核对包名、构建号、证书、单 ABI、v2/v3、16 KiB 对齐和归档完整性。签名材料仓库外保管。
- **CI 入口**：`.github/workflows/jbots-android.yml` 在 `develop` 手动触发，或由 `android-build.txt` 变更触发。限额打包作业用 `android.mjs --stage-ci` 只上传候选且不接触 JBots 签名凭据；独立签名作业不检出代码，验证包身份和既有证书，附最终 APK 与 SHA-256，不发布 Release、不回退临时证书。
- **定向入口**：`node --test scripts/jbots/android.test.mjs`；`cargo test --locked --manifest-path src/apps/mobile-nsh/native/Cargo.toml --features jbots --lib nas_`，去掉 `--features jbots` 并用 `github_tests` 对照默认登录；在 `src/nsh-ui` 跑 `nsh check`，以及 `nsh test test/controller-shell.test.tsx`、`nsh test test/nas-phone-connections.test.tsx`、`nsh test test/phone-alerts.test.tsx`。文案/主题按影响范围审计，完整矩阵见总方案。
- **历史本地证据**：目录阶段原生 23 过、1 真实服务器用例跳过，NSH 连接 12、控制器 25、通知 4 过；控制器测试曾有关闭后的异步拒绝日志。这些是迁移前的记录，不是迁移后回归或真机证据。
- **待取证**：先在包含全部迁移文件的干净检出复查入口和回归，再确认 CI 日志、产物签名和构建 15 → 后续包同签覆盖。锁屏/后台、通知点击、换网及实际直连/中继、多电脑归属另记；SSH 工作区、IM/Bot、离线派发未由本轮证据覆盖。未授权不推送、不发布、不操作真机。
