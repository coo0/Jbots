# H1 · 三端代码和上游修改点

本次是本地快照，不是最新上游合并结果。`origin/upstream-base` 在盘点时解析为 `d88e67b1c31abb1fac4173ee284de54793aacdfd`，也是与 `develop` 快照 `cbc9645c1ee3a263d7ef3588ef8e3f9de5a6b261` 的共同祖先。没有本地同名分支。两树相差 300 个文件（含配置、文档、测试和锁文件），**不是 300 个冲突**。未抓取新上游，也没有预测合并成功。

[逐文件清单](BASELINE.md) · [桌面](../desktop/HANDOVER.md) · [安卓](../android/HANDOVER.md) · [飞牛](../fnos/HANDOVER.md) · [迁移方案](../P0-06H.md)

| 首轮审查范围（按路径互斥） | 新增 | 原文件修改 | 负责人与处理原则 |
|---|---:|---:|---|
| 桌面 | 13 | 27 | 桌面：宿主、系统桥、平台打包；对照原版入口 |
| 安卓与移动 | 17 | 12 | 安卓：原生、手机视图和打包；保留其他移动平台 |
| 飞牛 | 52 | 9 | 飞牛：服务、管理台、FPK；不改变旧端路由 |
| 客户端共享与分流 | 12 | 65 | 客户端接口负责人；桌面、安卓共同验收，含端专用调用点 |
| 契约、装配、运行时与依赖 | 4 | 47 | 主窗口协调模块负责人；按层审查，不整体搬迁 |
| 产品配置、构建与发行 | 20 | 4 | 主窗口；端专属配置另计入各端 |
| 文档与协作 | 16 | 2 | 主窗口和分端维护人；按冻结基线计，不含本轮文档 |
| 合计 | 134 | 166 | A/M 表示 Git 状态，不代表专属性 |

## 分类与同步审查

**A 独立区**：`products/jbots/`、`scripts/jbots/`、`docs/jbots/`、`.github/workflows/jbots-*.yml`、`src/apps/relay-server/jbots-admin/`、飞牛 `jbots*` 专属模块、NSH 的 JBots 组件和 NAS 页面。原则上保留独立实现，但上游调整构建、接口或框架仍需回归。新增的通用适配文件不自动归 A。

**B 混合接入点**：同一文件有上游默认路径和 JBots 适配，只提取确认的产品差异。**C 通用能力或底层补丁**：保持原层，由模块负责人审核；不得直接覆盖。以下目录相对仓库根或 `src/crates/`，完整路径见明细。

| 类 | 入口或模块 | 合并前后必须比对 |
|---|---|---|
| B | `scripts/product-customization/projections.mjs`、桌面打包脚本、`package-mobile-nsh.mjs`、`sync-nsh-vendor-assets.mjs`、`build-desktop-web-ui.mjs` | 投影、原生与内嵌 Web 资源是否同源；切换产品后不能污染原版图标或缓存；校验真实包而非只看文件名。 |
| B | `src/nsh-ui/src/scenes/{SettingsScene,AccountDevicesPage,JBotsConnectionsPage}.tsx`、`ui/{AccountAuthModal,SignInView,AboutDialog,UpdateCapsule}.tsx` | JBots 设置、登录、品牌与更新门控；默认产品仍有原入口。`controllerPort()?.bindNas` 分流，不能只按屏幕宽度选平台。 |
| B | `src/nsh-ui/src/{bridge.ts,controller/,fleetStore.ts,ui/phone/,locales/}`、`design-system/packages/nsh-ui/src/welcome.tsx` | 控制器、连接切换、空闲态、通知跳转、文件/工作区调用、共享三语和欢迎页；复核直接调用与按所有者路由，保留旧端能力判断。 |
| B | `contracts/product-domains/src/account.rs`、`contracts/config-contracts/src/types.rs` | `AccountProvider::DeviceGroup` 与 `device_group`、账号投影和旧 Email/GitHub 身份兼容；桌宠和提交署名只改产品默认值，不覆盖显式设置。 |
| B | `assembly/core` 的构建、内置技能、工作区迁移、SSH 状态、`services/services-core/src/product_storage.rs`、`services/legacy-migration` | 产品目录、恢复身份、技能入口与存储隔离。双产品交替启动，不能互读配置、回退至上游服务或重置历史数据。 |
| B | `services/services-integrations/src/{account_identity,remote_connect}`、`assembly/core/src/service/remote_connect/account_runtime.rs` | 绑定、凭据、续期、目录和本地退出；撤销与暂时掉线分开；切换账号或服务端不继承旧授权。 |
| B | `src/apps/cli/src/{fleet_host,self_update}.rs`、`services-integrations` 的市场、浏览器与页面上传 | 无配置时禁用，不向上游地址静默回退；不得影响用户自配模型和原版默认路径。 |
| C | `services/link/src/{issuer,node,session}.rs`、`services/services-core/src/tls_provider*`、`third_party/easytier/OPENBITFUN-PATCH.md` 第 17 项及两个 WebSocket 文件 | 对照 `pinned_nas`、`allow_file_cache` 和 `create_instance_with_pinned_wss`；证书固定、端点限制、移动安全存储和未启用时默认行为同时保留。第三方升级先查补丁是否已吸收。 |
| C | `adapters/obp/src/server/{connection,e2e,http,mesh,mod}.rs`、桌面 `fleet`、`mesh`、飞牛 `routes/devices.rs` | 按身份和设备撤销；禁控断入站、不误断出站，不能以目录在线替代 Link 可达性。检查远程工作区、跨设备路由、断连恢复、无人值守派发。 |
| C | 根 `Cargo.toml`、锁文件、各端清单、`scripts/core-boundaries/rules/feature-rules.mjs`、根双语指南 | 依赖特性与层级、原生独立锁文件、许可证和双语约束；不能为了迁移放宽审计或引入整套桌面依赖。 |

## 跨端维护契约

- 飞牛维护管理目录、字段与缺省规则；桌面负责宿主上报及入站授权，安卓负责形态上报及移动适配。共享控件或协议变动先指定一名写入者，其他窗口只读对照与分别验收。`JBotsDeviceStatus.tsx` 共享 NSH 图标；Vue `DeviceStatus.vue` 对齐语义，不共享渲染代码。
- 管理清单：认证访问 `GET /directory/api/devices?view=management`，以响应头 `x-jbots-device-directory: 1` 区分能力，旧服务不承诺全量。按同组有效绑定、设备 ID 去重，本机只出现一次；绑定事务 ID 不代替 Link ID。非空别名优先。180 秒认证轮询窗口仅表示近期活跃，未知不推断。
- 形态：管理请求头 `x-jbots-device-form-factor: phone|tablet` 只更新自身移动绑定；响应可选 `device_form_factor`。旧绑定刷新无需重登，缺少可靠值用通用移动图标；原主机目录不承担形态写入。
- 控制目标：非本机、明确在线且允许远控、协议兼容并满足 Link 条件的电脑。离线、禁控、未知、手机和平板仍可管理，不能作为控制目标。状态展示不构成授权；断线恢复与历史会话也要重新核实目标。

## 本轮开始前的工作树（不计入 300 个文件）

- 已跟踪变化：`.gitignore`、`scripts/jbots/limits.mjs`、`src/nsh-ui/src/deviceActions.tsx`、`src/nsh-ui/src/scenes/JBotsConnectionsPage.tsx`、`src/nsh-ui/test/controller-shell.test.tsx`，另有 `docs/jbots/{HANDOVER,ROADMAP}.md` 混合记录。桌面 `allowClear` 与共享重命名参数必须成组审核，不能拿当前工作树替代已提交版本。
- 未跟踪：`scripts/jbots/limits.test.mjs`、`src/nsh-ui/test/{fixtures/nasPhoneConnections.tsx,nas-phone-connections.test.tsx,phone-alerts.test.tsx}`、`docs/jbots/{ANDROID-REMOTE-CONTROL,DEVICE-DIRECTORY,P0-07-ANDROID}.md`。这些材料尚不能视为干净检出已有。本轮保留原位，不代为提交。

## 复核方式

```bash
git merge-base d88e67b1c cbc9645c1
git diff --name-status d88e67b1c cbc9645c1
git diff d88e67b1c cbc9645c1 -- src/crates/services/link/src/session.rs
git status --short --untracked-files=all
```

清单是固定历史快照。后续另记已审查的上游和集成提交，分开看新增上游差异、JBots 变化和工作树。不能用文件数代替行为回归；实际演练见[上游同步与回退](../UPSTREAM-SYNC.md)。
