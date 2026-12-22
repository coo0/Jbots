# JBots 技术架构与源码复用方案

> 当前进度以[开发交接](HANDOVER.md)为准。P1 为历史设计与实验，不代表 develop 已具备 Bot 功能。归档索引仅标明原资料位置，外部参考源码与原始日志不随仓库分发。

版本 0.7｜当前优先级：独立发行与持续同步。执行顺序见[开发计划](ROADMAP.md)。

## 当前决策：一套源码，两条更新路径

先保留 OpenBitFun 的功能与界面，建立可独立构建、部署、签名和发布的 JBots 发行版。Windows、macOS、Linux、手机端和自建中转共用同一上游版本基点。现有 Bot 改动随快照保存，不把优化助理或重做手机界面作为发行前置条件。

| 层次 | 所有权与边界 |
|---|---|
| 上游源码 | 保留原始历史和上游默认产品，优先使用配置与窄接口；不全局替换包名、协议、许可证或第三方声明。记录基点与许可复核结果。 |
| 产品配置 | 从 `products/jbots/product.jsonc` 出发，按平台投影名称、图标、应用标识、目录、单实例、深链、官网及服务地址。缺少配置时拒绝发布或禁用相应联网功能，不回退官方更新。签名私钥不入库。 |
| 桌面 | 三平台共享内核，平台包各自管理安装、升级、卸载与系统注册。与上游并存时数据、进程、缓存和更新相互隔离。 |
| 中转与手机 | 复用上游中转协议和移动源码，独立部署地址、手机包标识、签名与渠道。先验证设备配对和既有远控，不承诺新增任务已跨端；中转不执行 Worker。 |
| 自有扩展 | 保留 P1 成果，后续按 P1-05.5 逐步抽离。发行基线与功能开发分开验收。 |

**源码同步**：维护者从只读 upstream 选择提交，在隔离分支合并并验证，再进入自有仓库。**客户端升级**：仅从 JBots 批准的发布渠道取得匹配产品、平台、架构和版本的包并验证签名；移动端遵循对应分发渠道。上游发布不自动触发 JBots 发布或客户端更新。

## 历史方案与 P1 储备（原 0.6）

以下保留早期实验、原始边界与复用证据；涉及首版范围、手机重设计和 Bot 排期的旧约定，由上文及新版计划取代。历史相对链接以外层工作区 `docs/` 为基准。

## 1. 首版做什么

**OpenBitFun 是唯一技术底座。** 沿用桌面执行内核、Fleet、Link/OBP、配套自建中继和 Android 原生控制层。JBots 自主设计手机界面和任务交互；PiBot 只作交互参考，不移植代码、协议或部署组件。实施见[第一阶段计划](ROADMAP.md)。

**沿用 OpenBitFun 桌面应用的运行方式。后台指不占用前台对话，不指脱离桌面应用继续运行。** 默认一个通用助理，额外 Bot 由用户创建，彼此平等。Worker 是任务的执行会话，不是需要用户管理的角色。

| 范围 | 第一版要做 | 暂时不做 |
|---|---|---|
| 运行端 | Windows / macOS 桌面内置执行能力；应用退出停止本机 Worker | 独立常驻 Host、Daemon 接管、开机自启、无桌面 Linux 服务、轻量 Runner |
| 助理 | Claw + 默认 SOUL.md 分工规则；多 Bot 分开管理配置、人设、历史、权限和记忆 | 职业 Bot 团队、群聊、默认跨 Bot 共享记忆 |
| 任务 | 并发派发、状态列表、追加要求、修改、取消、审批、结果卡和历史 | 重写调度器、任意步骤热修改、断点续跑、自动重试有副作用的操作 |
| 远控 | 桌面切换本机与授权远端；Android 仅控制；通过中继查看和操作同一批任务 | 跨机自动迁移、手机执行、自研传输协议、离线系统推送保证 |

### 1.1 实测如何影响取舍

| 证据 | 观察 | 对首版的影响 |
|---|---|---|
| Python 进程原型（归档索引：`jbots-p0/run.log`） | 客户进程断开后独立进程仍能写入、重连读回。未运行 Claw | 仅作原理对照，不采用独立服务方案，不作为桌面退出测试 |
| 原生 Standard 双任务（归档索引：`jbots-p0/native-787df769.log`） | 两个任务运行期间前台回答 391，结果自动回送；普通写入直接成功 | 复用原生会话和回送。未验证真实审批提醒，不能判定通过 |
| Claw A/B 对照（归档索引：`jbots-p0/claw-ab-678c9491.json`） | 同样两问，默认助理在前台调用 8 次工具；只追加 SOUL.md 分工规则后，先派发、再回答 14:35、最后汇报。首条受理回复约 60.5 秒 | 默认采用 B 组；剔除规则保存前启动的试次。单次成功不保证稳定，不依赖人设实施权限控制 |
| Claw 三任务（归档索引：`jbots-p0/claw-multi-bbde6ff1.json`） | 三个轮次开始相差 148 毫秒；甲继续，乙取消旧轮次后在同一会话重提，丙确认取消。前台答 18:40，随后依次汇报乙、甲 | 保留任务身份，区分每次执行。并发指轮次时间重叠，不等于模型同时推理 |

三任务从首轮开始约 29.6 秒启动 Worker，74.7 秒才结束受理答复；乙、甲的回报轮次分别约 33.4、20.6 秒。这些是单次观测，不是接口延迟或性能承诺。任务列表应直接显示引擎事件，不等待模型写完；默认只提示状态，用户主动要求时才总结。实测通过原生会话接口发消息，尚未验证完整桌面交互、跨端连接、退出清理或多 Bot 隔离。

## 2. 部署和数据归属

```text
家庭桌面（控制端） ─┐
                    ├─ Link 直连或自建中继 ─ 公司桌面应用（执行端）
Android（控制端）───┘              ├─ 本地界面、设备授权与任务记录
                                   ├─ Bot A：Claw → Worker 1、2
                                   └─ Bot B：独立 Claw 与数据
```

Host 在本文仅指执行端桌面应用内的模块，没有独立进程。家庭桌面也能执行自己的本地任务。设备同步的是授权设备目录和状态视图，不复制项目。执行机以 `host_id + bot_id` 区分资源，拥有文件、模型凭据、会话和任务记录。中继只转发密文及必要路由信息，不接管任务。手机不保存模型凭据。

**P0-06 飞牛个人中转站：一台 NAS、多个独立账号。** 安装管理员只管理局域网 Web，每个新增绑定密码创建独立组，同密码归组，目录与 Link 按组 ID 隔离，改密不更改组 ID。客户端填地址和密码，无需注册、审批或自行保管长密钥。设备加入与管理员会话分离，NAS 不运行 AI。旧版独立多组接口仅保留兼容。

JB02 首次绑定对每个有效组独立握手，仅接受唯一匹配；最多 32 组，共用 NAS 随机盐，客户端只派生一次。JB01 仅兼容单有效绑定。首次连入使用 SPAKE2（RustCrypto）及每次独立的会话密钥，以 ChaCha20-Poly1305 分方向保护设备名、一次性票据和中转证书。服务器保存随机盐与 PBKDF2-HMAC-SHA256（600000 轮）派生值，派生值等同于入组凭据，数据库必须私有。中转协议是 JBots 自有封装，尚未独立安全审计。后续 HTTPS/WSS 固定认证过的证书，外部域名或映射端口不需要写进飞牛配置。凭据使用产品独立保险库，绑定密码不写入客户端持久配置。飞牛 2.0.5 管理页新增或改密时另存经 ChaCha20-Poly1305 保护的副本，以账号 ID 作关联数据；密钥通过管理员密码和独立用途的盐派生，仅在管理会话中使用。HTTP 管理仅限可信内网。

独立 `jbots-relay` 进程把 `/account`、`/directory` 和 `/mesh/v1` 挂在同一 HTTPS 站点后，目录与签发器在进程内核验本地身份，复用原有按账号隔离的目录和 Link 网络。控制服务不代替 Link 流量节点。当前按入组授权编号撤销仅使身份令牌及续期失效，不能替代目录设备删除、已发票据失效、OBP 缓存清理或活动连接关闭。上线前必须验证这些链路及设备绑定，不能只以成功登录作为上线证据。

**P0-06 后续规划：模型服务商自动同步（未实现）。** 在自建中转部署中预留独立的配置存储能力，与流量转发分开。执行端首次启用同步时选择可共享的服务商和凭据；服务端按授权范围保存版本化的端到端加密快照，不保存明文 API 密钥或解密私钥。中转接入凭据不兼作快照解密密钥。新执行端完成授权后自动拉取、解密并将凭据写入本机安全存储，原配置电脑无需在线。后续设计需覆盖设备授权与密钥恢复、撤销和轮换；不向仅用于控制的手机或浏览器分发模型凭据。

| 操作 | 首版规定（待验收） |
|---|---|
| 切换会话、最小化、关窗但应用仍在运行 | 本地任务继续，取决于应用进程是否还在，不按窗口是否可见判断 |
| 手机断开、家庭控制端退出、中继断线 | 公司任务继续；断联显示最后同步时间，重连补状态，禁止自动改为本地执行 |
| 完全退出执行端应用 | 提示未完成任务；确认后停止接单，取消本机活动轮次，清理所管子进程并保存状态；远端显示离线。退出家庭桌面只停止家庭本机任务 |
| 重开应用或异常退出后重启 | 恢复历史和已保存产物；已确认取消显示已取消，未确认结束的旧任务标记中断，旧审批失效。只允许用户检查后手动重试，不自动续跑 |

## 3. 前台助理与后台任务

每台主机默认一个通用 Bot，可新增同等能力的独立 Bot。无需职业设定。前台只处理交流、授权范围内的轻量查询和任务管理。讨论方案不产生写入；明确要求执行才建任务，目标或作用范围有歧义时先澄清。

1. **接单**：前台将目标、约束、选定工作区、必要资料引用、验收标准写成任务。Host 校验权限和 `request_id`，事务写入 Task 与排队事件后立即返回 `task_id`。只承诺已受理，不把排队写成已执行。不得等待 Worker 结束。
2. **执行**：调度器按 Bot 公平取任务，独立创建 Run、Worker 和引擎 Session。每次运行绑定 `workspace_id` 和配置快照。Worker 默认不能再派活。前台拥有单独请求队列，按供应商并发配额预留容量；配额仅为 1 时展示降级，可选择独立前台模型，不能保证同时推理。
3. **隔离**：只读任务共享只读视图；Git 写任务使用独立 worktree，记录基准提交、未提交改动是否纳入、输出 diff；无 Git 时使用独立输出目录或路径写锁。合并前检测冲突，不自动覆盖用户文件。桌面控制按设备独占。worktree 不是权限沙箱。
4. **介入**：给目标任务追加指令时明确 task_id。若引擎不支持中途补充，排到该任务下一轮，不占用前台会话。待审批时释放可释放的调度资源，保持运行句柄。取消先标记正在取消，等待引擎结算并检查残留子进程后再宣布结束。
5. **交付**：终态、产物引用、验证结果和通知写入同一事务。原对话收到单独回执卡，不插入正在生成的答复。卡片包括摘要、改动、测试结果、未验证项、耗时和可得的费用数据；通常无需额外模型总结。继续修改时沿用任务关联，新建 Run。

### 最小持久化与恢复

桌面后端内置任务模块，建议 SQLite WAL 保存映射与事件，不另起服务。引擎保存会话原文。一个 Task 对应用户目标，Worker Session 承载上下文，Run 对应一次执行轮次。变更目标时先确认旧轮次停止，再沿用会话新建 Run；旧结果保留在历史，不得覆盖新版本。取消不回滚已经发生的写入。

| 数据 | 关键字段与约束 |
|---|---|
| Bot、Memory | bot_id、配置版本、独立数据根、密钥引用、记忆作用域；按 Bot 分区检索，禁止默认跨 Bot 提取或加载。|
| Task | task_id、来源对话、目标、workspace_id、状态、revision、request_id；同一请求重送返回原任务。|
| Run | run_id、task_id、attempt、engine_session_id、turn_id、租约、启动操作号、工作区引用、终态原因；同一任务默认至多一个活动 Run。|
| Approval | run_id、session、turn、请求号、动作摘要、时效、决策者；仅映射引擎授权，不能凭本地记录绕过引擎。|
| Event、Outbox | 单调 seq、事件 ID、任务版本、接收端游标；允许重复传输，客户端按事件 ID 去重。|

状态：`queued → starting → running ↔ waiting_approval → succeeded / failed`；取消走 `cancelling → cancelled`，结果不明走 `interrupted`。事件按任务版本和轮次匹配；过期受理消息不得令终态退回运行中。手动重试前提示检查外部副作用。

## 4. 源码证据与复用边界

### OpenBitFun · release/2.0.0-preview · d88e67b1c31abb1fac4173ee284de54793aacdfd

#### 个人助理：六个问题

1. **如何创建、保存？** [前端创建](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/nsh-ui/src/assistantStore.ts#L394-L427) → [桌面命令](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/desktop/src/api/commands.rs#L1474-L1533) → [工作区服务](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/service/workspace/service.rs#L1070-L1115)。按 ID 建目录，缺失时补齐 BOOTSTRAP、SOUL、USER、IDENTITY 四份 Markdown；[工作区记录与主助理选择](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/service/workspace/service.rs#L2230-L2306)写入 workspace_data.json。主助理只是默认入口，不是其他 Bot 的上级。保留独立历史，首次启动幂等创建一个；模型、密钥和权限另按 Bot 显式解析，不从不同目录推断配置隔离。后台创建不能切换用户当前工作区。
2. **有自动长期记忆吗？** 有，但不是每个助理一份。[采集范围](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/memories/session_roots.rs#L15-L56)覆盖本机普通和助理工作区，排除 Remote。开启生成后，[提炼流程](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/memories/service.rs#L335-L514)读取已持久化轮次、过滤外部上下文、模型提炼后写 SQLite；[整理器](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/memories/runner.rs#L362-L530)组织候选并调用内部 Agent。[提示构建](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/agents/prompt_builder/prompt_builder_impl.rs#L517-L546)按使用开关、远程状态和模式加载全局摘要。过滤人设不是隔离。首版多 Bot 前先关闭共享生成与注入，限制文件访问；再把来源白名单、数据库、整理目录、摘要和清除操作全部绑定 bot_id，Worker 默认不进入长期记忆。
3. **助理就是 Claw 吗？** 助理是持久工作区，Claw 是执行模式。[桌面后端测试](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/desktop/src/api/agentic_api.rs#L5472-L5525)与 [CLI Peer 测试](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/cli/src/peer_host/commands/session.rs#L2558-L2602)表明标准助理会话受 Claw 限制。[Claw 策略](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/agents/definitions/modes/claw.rs#L72-L107)允许记忆且非只读。保留前台 Claw；后台在授权项目工作区另开执行会话，不强改助理模式。讨论时由工具策略限制写入，不依赖提示词。
4. **派完能继续聊天吗？** [SessionMessage](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/tools/implementations/session_message_tool.rs#L643-L828)解析或新建目标，附回程路由，等待提交受理后返回目标 ID，不等任务结果。[调度器](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/coordination/scheduler.rs#L1448-L1531)对忙会话可排队。前台能结束本轮，但模型是否继续调用工具是另一件事。JBots 受理后明确结束派发轮次；两个任务用两个会话，不让前台调用 AgentWait。Spawn/Fork 仅用于任务内部拆分，不用子任务句柄代替持久任务 ID。
5. **能跨轮主动汇报吗？** 能，前提是运行时存活、路由有效。[执行结算](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/coordination/coordinator.rs#L3839-L3873) → [结果分流](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/coordination/scheduler.rs#L2900-L2923) → [向来源注入新轮次](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/assembly/core/src/agentic/coordination/scheduler.rs#L2601-L2639)。来源忙时可能排队；来源主动取消对应请求可抑制取消回送。它会触发新一轮推理，不是可靠的离线通知。JBots 默认在结算处写结果卡，替代同一任务的自动模型回送；只在需要判断时唤醒助理。审批单独走待处理事件，不能等终态。用 run_id 和事件类型去重，避免双重通知。
6. **关窗口还能工作吗？** 要看谁持有运行时。窗口隐藏且后端仍活与[桌面后端关闭](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/desktop/src/backend_protocol/ffi.rs#L490-L519)不同，未证实各平台关窗策略或退出后会移交活动轮次。[CLI 说明](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/cli/README.md#L169-L190)区分常驻 daemon、定时调度权接管和运行中断；Cron 接管不等于接管正在执行的工具。[独立派发](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/cli/README.md#L310-L317)支持提交端断开，不能据此保证普通 SessionMessage 过重启续跑。公司 Host 在线时手机可离线；执行机重启后先对账，再决定续做。

#### 改造切入点与备选接口

| 归属 | 首版源码复用方案 |
|---|---|
| 原生复用 | 上述个人助理工作区、Claw、模型工具、SessionMessage、调度和结算。保留[引擎审批](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/third_party/agent-sdk/src/crates/runtime/src/engine/permission.rs#L278-L377)及[运行租约](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/third_party/agent-sdk/src/crates/runtime/src/engine/scheduler/session_executions.rs#L7-L51)；SessionControl 发起取消，结算决定终态。 |
| 定向改造 | 新助理模板内置 B 组原则：讨论与轻量查询直接答，多文件研究和执行工作按任务派发到授权项目，受理即结束本轮，不等待、不轮询，失败如实说明。保留用户既有人设。按 Bot 隔离记忆读写；将普通回送改为事件卡，防止重复汇报。 |
| JBots 新增 | 在桌面后端把任务登记接到派发前，把映射和状态记录接到受理与结算处；新增任务列表、直接取消/修改、审批入口、未读游标和退出清理。先在独立开发分支集成，参考仓库只读。 |
| 远程适配 | 核查[移动控制端](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/README.md#L1-L11)和[中继说明](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/relay-server/README.md#L13-L35)，复用可适配的设备目录与通道，不直接绑定上游生产账号，不假设旧中继兼容。 |
| 非首版依赖 | 不拆 [SDK](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/execution/agent-runtime/src/sdk.rs#L1-L18)，不托管 [CLI Server](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/cli/src/server_host.rs#L1-L95) 或[无头 Host](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/cli/src/obp_host.rs#L1-L19)。 |

### PiBot · 仅交互参考

只观察手机端切换设备、查看进度、审批反馈和断线提示。JBots 自行设计页面与交互，不引入其客户端、Brain、网关、SDK 或中继。

### Orca · 1b2fe464568416098f4ffeec83bd8027249598a7

| 源码依据 | 判定与用法 |
|---|---|
| 触发器与回执目标（归档索引：`references/Orca/src/cli/automations/automation-bot-create.ts#L162-L170`）、Worker 启动参数（归档索引：`references/Orca/src/cli/orchestration/workers/worker-launch-handler.ts#L35-L100`） | 借鉴任务来源、回执目的地和 dispatchId；定时、Webhook 后续统一为任务入口。不移植终端面板生命周期。|
| 工作树与启动（归档索引：`references/Orca/src/cli/workspaces/worktree-create-agent-launch.ts#L42-L149`）、超时重放测试（归档索引：`references/Orca/src/cli/orchestration/messages/orchestration-send-timeout-retry.test.ts#L96-L152`） | 创建工作区与启动执行分开记账。展示失败不重启；超时不代表无副作用。将这些情形改写为 JBots 回归测试。|
| 手机链路能力过滤（归档索引：`references/Orca/src/main/runtime/mobile-desktop-relay/relayed-phone-frames.ts#L19-L99`）、订阅队列（归档索引：`references/Orca/src/shared/remote-runtime/rpc/runtime-rpc-subscription-queue.ts#L4-L80`） | 按路径声明能力，断连释放订阅而非取消任务；不直接移植 Electron 运行环境。|

## 5. 接口和跨端一致性

以下为 JBots 内部接口草案，并非上游已有 API。桌面本地界面直接调用进程内模块，远端通过受限协议调用同一套任务操作；不增加本机常驻服务。

- 客户端：`hello(version, capabilities)`、`snapshot(host, bot)`、`subscribe(after_seq)`、`chat.send`、`task.create/steer/cancel`、`approval.decide`、`artifact.read`。写操作携带 request_id 与期望版本。远端只开放授权子集，禁止原样代理整个引擎 RPC。
- 引擎：`capabilities / createSession / submit / events / steer / decide / cancel / settle`。按 `host → bot → task → run → session → turn` 校验映射。Host 持有事件泵，不把终端原始日志默认同步到手机。
- 初次连接：Host 返回有游标的快照，客户端从该游标补事件；游标过期重拉快照。高频日志合并，审批与终态不可丢。多端同时审批仅第一条有效决策获准提交，其他端显示最新结果；引擎确认前显示“提交中”。
- 远程：通过同一身份体系的设备目录发现已授权设备，Fleet 按执行设备路由，OBP 经 OpenBitFun Link 直连或自建节点转发。设备权限由执行端校验，支持撤权。任务接口是现有命令和事件的业务扩展，不另建网络协议。

- 通知：在线推事件，断线重连补收。首版不承诺安卓后台推送、主机休眠期间执行或退出后继续工作。

### 5.1 手机端：保留原生控制层，重新设计界面

以 [mobile-nsh](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/README.md) 为起点，在 [App.tsx](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/App.tsx) 接入 JBots 自主设计的移动视图，通过 [nativeController.ts](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/src/nativeController.ts) 调用原生能力。保留[账号与设备注册](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/native/src/controller.rs#L480-L532)、[设备凭据](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/native/src/keystore_android.rs)、[OBP 会话](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/native/src/obp.rs#L71-L96)。手机不运行 Worker，不照搬桌面布局。

| 页面 | 用户操作与边界 |
|---|---|
| 助理 | 明示当前执行设备与 Bot；发消息、交办工作、继续对话。 |
| 任务 | 按设备和 Bot 查看状态、产物，追加、替换、取消时核对版本。 |
| 消息 | 展示完成、失败和审批；以引擎确认结果刷新其他设备，断线不自动重发决定。 |
| 设备 | 选择授权电脑，显示在线状态与最近同步时间；离线禁止写入，不切回本地代执行。 |

### 5.2 自建服务与第四阶段验收

按 [2.0 私有部署说明](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/relay-server/README.md#L48-L74)、[服务拓扑](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/deploy/super/README.md#L10-L48)和 [Link 节点部署](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/deploy/easytier)准备设备目录及数据库、Mesh 凭证签发和 Link 节点。目录处理身份与设备元数据，不转发任务正文；中继只转发加密流量。独立运营还需自有身份服务、登录回调与验签，统一配置桌面及[手机端点](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/apps/mobile-nsh/native/src/account.rs)并匹配构建。仅改 Relay 地址不足以独立部署。不使用旧版 Relay，浏览器网关非首版必需。

第四阶段验证 [Fleet 路由](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/crates/adapters/obp/src/fleet/router.rs#L210-L240)与[断线补读](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/src/nsh-ui/src/backendResync.ts#L124-L169)：分别测试同网直连、跨网强制自建中继；核实无官方服务依赖，家庭桌面和安卓同时控制公司任务。双端审批仅一次生效，断线先补状态不重放写入，撤权立即失效。控制端退出不影响执行端，执行端退出停止 Worker。以上为目标，尚未部署或真机验收。

## 6. 首版实施顺序和验收门槛

以下是 JBots 验收用例，不把安装版实验视为成品验收。

| 顺序 | 必须通过 |
|---|---|
| 1 本地任务 | 重放 A/B 与三任务用例，额外覆盖轻量问题不派活、派发失败不报成功、延迟回执不重复。记录提交、受理、首字、结算时间。修改乙后只交付新版，取消丙不影响甲。 |
| 2 退出与历史 | Windows、macOS 分别测关窗留进程和完全退出；退出时覆盖排队、执行、等待审批，确认无受管 Worker 残留。重开历史可查、旧审批无效、无自动重投。 |
| 3 隔离与审批 | 两个 Bot 植入不同测试标记，交叉检查采集、检索、文件权限和清除；未通过不开放多 Bot。用确需审批的安全样例验证提醒、拒绝无写入、批准只执行一次。 |
| 4 三端联调 | 公司机执行，家庭桌面和 Android 同看、追加、取消、审批。控制端断开不影响执行端；重连补收，双端竞争只采纳一次，撤权阻止后续访问，执行端退出显示离线。 |

## 7. 复用治理

- [OpenBitFun](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/LICENSE)、[其内置 SDK](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/third_party/agent-sdk/LICENSE)、Orca（归档索引：`references/Orca/LICENSE`） 当前快照为 MIT，复制和分发时保留对应版权及许可；另查 [OpenBitFun 第三方声明](https://github.com/coo0/Jbots/blob/d88e67b1c31abb1fac4173ee284de54793aacdfd/THIRD_PARTY_NOTICES.md)。
- PiBot 仅用于交互观察，不打包其源码或资产。
- `references/` 仅作研究基线，不整体打包。生产依赖锁定提交与校验值，记录来源、补丁、许可、责任模块；升级重跑第 6 节用例。先做契约测试再决定是否维护补丁分支。本次修订只更新方案，不修改上游源码。

## 8. P1-05 第五轮：主助理与 Worker 分栏

第四轮实测：完成事件不再向主会话追加报告轮次，但「查看」误用了主会话导航，导致主标签切走。第五轮改为以下约定，取代早期自动回送方案。

- **复用边界**：能直接复用的就复用，业务不同的就独立封装。[任务栏](https://github.com/coo0/Jbots/blob/96f6a5fe384d266c5cae5b843cf2a58b692e843b/src/nsh-ui/src/ui/JBotsTaskPanel.tsx)复用 ChatComposerQueue、ChatComposerQueueItem、Button 和 TextLabel，与原生待发送队列分开。任务排序、标题和统计集中在[展示规则](https://github.com/coo0/Jbots/blob/96f6a5fe384d266c5cae5b843cf2a58b692e843b/src/nsh-ui/src/jbotsTaskPresentation.ts)。
- **生命周期**：沿用桌面宿主，退出后不常驻、不自动续跑。按 owner + task 登记，修订沿用 task、检查 version。Worker 终态通过 jbots://task-changed 推送，jbots_list_tasks 补快照。[任务状态](https://github.com/coo0/Jbots/blob/96f6a5fe384d266c5cae5b843cf2a58b692e843b/src/nsh-ui/src/jbotsTaskStore.ts)只展示当前来源的可见任务，已读和隐藏按 owner、Worker、轮次、状态记录。任务栏与系统通知共用标题，不回填报告全文、不发起总结调用。
- **三个名字**：[批量派发工具](https://github.com/coo0/Jbots/blob/96f6a5fe384d266c5cae5b843cf2a58b692e843b/src/crates/assembly/core/src/agentic/tools/implementations/jbots_tasks.rs)区分稳定标识 task、业务标题 title、message 中的交付要求。改目标时提供新业务标题，例如「Orca 启动超时防重复执行」；「乙修订版」可作为报告标题，单独传来该标签不覆盖原业务名。历史记录缺少业务标题时从任务名回退，不猜测新目标、不重写数据。
- **查看路径**：任务行、折叠完成提示和历史报告链接复用[原生分栏](https://github.com/coo0/Jbots/blob/96f6a5fe384d266c5cae5b843cf2a58b692e843b/src/nsh-ui/src/splitSessionStore.ts)的 selectSecondarySession，以设备、Worker 会话及工作区定位。左侧主助理不换会话；右侧复用同一栏，不创建 Worker、不调用模型。已有旁路问答时沿用关闭确认；任务栏在右栏选中后才标已读，不代表历史加载成功。紧凑布局提示加宽，不回退到切换主标签。

交互规范、回归命令及待实测项见[第一阶段开发计划第 8 节](ROADMAP.md)。
