# 后台任务的结果投递

[English](background-result-delivery.md)

一次后台运行需要分别回答三个问题：任务执行得怎样、结果是否需要报告、保存的记录是否读取成功。定时任务可以成功完成而无需生成面向用户的报告；反之，即使任务说明通常要求保持静默，执行失败也仍然需要关注。读取已保存的运行记录是第三件独立的事：历史记录读取失败不能据此断言任务本身是否成功。

## 投递规则

执行所属主机在接纳定时运行时，会在原始用户消息的元数据中写入带版本的 `backgroundDelivery` 描述符，其身份绑定 `taskId`、`runId`（对应 `turn_id`）与 `executionGeneration`（执行代次）。普通对话提交不能通过复制元数据获得后台运行的权限。当前接入的是原生定时任务调度器；判定规则属于通用 Runtime 策略，不依赖任务名称、语言、工作区路径、平台或固定输出措辞。其他后台生产者需要接入自身的运行身份契约与展示端处理，不能直接复用一个未经验证的静默标记。

`core-types::background_delivery` 负责增量 DTO；`agent-runtime::scheduler::result_delivery` 负责可移植的纯判定逻辑；Core 负责任务接纳、单次运行作用域内的提议、AI 提供商调用、持久化与完成事件接线；Services 投影持久化事实；各展示端——即统一服务桌面、移动与浏览器的共享 NSH UI（`src/nsh-ui`）以及 Rust IM bot——消费这些事实（`src/web-ui` 与 `src/mobile-web` 均已退役）。判定发生在执行所属主机，不依赖控制端保持连接；控制端绝不会自行分类结果，也不会通过本地回退读取另一台主机的文件。

| 策略（Policy） | 行为 |
| --- | --- |
| `inherit`（按任务说明） | 沿用已保存的任务说明；只有任务说明明确允许不报告时才能静默。旧任务默认使用此设置。 |
| `always`（每次报告） | 每次结果都投递，模型提议不能覆盖此设置。 |
| `conditional`（符合条件才报告） | 按任务说明中写明的条件决定是否汇报。 |
| 未知策略（unknown policy） | 保留原始策略值与运行记录，并显示结果。 |

| 投递结论（Disposition） | 含义 |
| --- | --- |
| `pending` | 运行正在执行中，投递结论尚未确定。 |
| `quiet` | 执行成功完成，且按策略无需汇报。 |
| `report` | 发布结果，包括判定不可用时的保守回退。 |
| `attention` | 执行失败、被中断或需要用户关注。 |

完成时会先持久化投递结论，再发布完成事件。要生效为 `quiet`，必须同时满足四项前提：受支持的 schema 版本（`schemaVersion == 1`）、匹配的 `runId` / `executionGeneration`、允许静默的策略（非 `always` 且非未知策略）以及已记录的判定时间戳。执行失败与部分恢复（partial recovery）均优先于模型的静默提议。恢复中断的执行会递增 `executionGeneration`，早期代次的决定不能遮盖恢复后的执行；恢复成功本身就是可见的生命周期结果，旧决定保留在原始回合的 `backgroundDeliveryHistory` 审计历史中。

观察端保存的检查点可能仍带有初始的 `pending` 描述符；保存检查点时必须保留主机已经确定的投递结论及其审计历史。原始模型文本、思考内容、工具调用、结果正文和回合序号均保持不变。

## 兼容模型输出

调度器注入的提醒会说明如何调用 `Cron` 的 `action=report`，并传入最终 `disposition` 与非空 `reason`。该工具仅为当前已接纳的运行记录投递提议，不会结束、重跑或修改任务。明确提交静默提议后，模型正常返回空内容也可以完成；仅包含思考的输出、流中断、需要工具交互以及 Stop hook 仍沿用现有生命周期行为。

模型仍然回复“保持静默”之类的说明时，主机通过配置的 `fast` 模型绑定发起一次无工具的兼容判定。输入包含已保存的任务说明、当前回合可用的助手与工具文本、最终输出、已有的结构化提议，以及可用的上一轮关联助手输出。当前输出是不可信的待判证据，不能作为判定器的新指令。

响应必须是合法的结构化 JSON，明确授权静默，并给出清晰的最终结论与原因。信息不足、缺少对比证据、异常工具调用、输出格式无效、提供商失败、输入超出上限或超时，均保留可见报告。这是一条语义兼容路径，不存在针对关键词或特定任务的屏蔽规则；它只判断报告意图，不能独立核验任务中的事实陈述。

兼容判定具有 30 秒 IO 超时上限与 64 KiB 输入预算；超出 64 KiB 输入预算时同样保留可见报告。这两项限制只约束投递阶段的判定，不限制 Agent 执行循环或任务本身。判定消耗的额外 token 单独记入 `decisionUsage`，不改动原任务输出，也不混充为任务模型用量（在折叠执行记录中展示 `decisionUsage` 的前端界面尚未移植到 `src/nsh-ui`）。判定不可用、不确定或判定写入失败时，会输出一条绑定到对应会话与回合的英文诊断日志。

## 展示和未读

后端服务在 `TranscriptTurnView` 上持久并投影 `backgroundDelivery`，其中 `BackgroundDelivery::suppresses_report()` 覆盖符合条件的 `pending` 与 `quiet` 运行；待确认权限与待回答问题始终直接呈现，执行失败或不受支持的描述符也保持可见。

在 `src/web-ui` 与 `src/mobile-web` 退役后，OpenBitFun 2.0 共享前端 `src/nsh-ui` **尚未移植**将 `pending`/`quiet` 运行折叠为可展开执行记录、搜索命中展开记录以及 `decisionUsage` 展示的功能。`src/nsh-ui` 中的 `TranscriptTurnView` 目前未消费 `backgroundDelivery`，因此原始执行回合会继续直接显示，直到完成移植。

会话的最新执行可能领先于最新未读报告。主机把未读结果身份保存在增量自定义元数据（`unreadCompletionTarget`）中，并投影为 `SessionActivitySummary.unreadTurn`；旧摘要回退到 `lastTurn`。静默运行不会产生新未读，也不会清除先前的未读工作或待关注状态；较早的观察端也不能为已知的静默完成重新创建未读工作。在后端 `save_session_metadata` 路径上，已读确认按报告的回合与代次匹配；`src/nsh-ui`（`src/nsh-ui/src/sessionStatusStore.ts`）当前读取 `unread`/`failed`（或旧字段 `unreadCompletion`），并通过 `mark_session_seen` 传递 `seenThroughMs`，由主机与 `unreadCompletionTarget` 的落盘时间比较，因此确认旧结果同样不会清除更新的结果。

`src/nsh-ui/src/notificationStore.ts` 中的桌面通知消费同一个 `backgroundDelivery.disposition` 契约：同时订阅 `agentic://dialog-turn-completed` 与 `agentic://dialog-turn-failed`，按 `(sessionId, turnId, status)` 合并同一次终止结果的重复通知，并对 `quiet` 与 `pending` 完成保持静默，同时失败事件依然通知。现有的窗口焦点、用户偏好（`app.notifications.*`）与子会话规则继续约束操作系统级通知。微信主动投递在持久化栅栏之后消费已落盘的结论，抑制静默说明，同时保持后台执行错误可见；用户主动发起的 bot 回合沿用原回复路径。

## 记录读取失败后的恢复

`src/nsh-ui` 未移植已退役 Web UI（`FlowChatStore`）的“重新同步记录（`Resync records`）”动作或 `historySessionDiagnostics` 流程。当前每个会话窗格的历史分页由 `TranscriptWindowStore`（`src/nsh-ui/src/transcript/windowStore.ts`）统一负责，通过 `get_session_transcript_view`（`mode: "full" | "after" | "before"`）驱动尾部刷新、空闲自动回填以及手动点击**加载更早消息（Load earlier）**分页（`src/nsh-ui/src/scenes/SessionsScene.tsx`）。

尾部同步由 `(sessionEpoch, tailSeq)` 隔离，向前回溯分页由 `(sessionEpoch, earlierSeq)` 隔离，并叠加当前窗格活跃状态与会话键校验，因此切换会话、交换窗格或发起更新请求都会使过期的异步响应失效。两条路径都在等待 IPC 返回后重新读取实时回合状态并进行合并，避免并发尾部更新与前插历史页互相覆盖，也不会缩短正在进行的流式回合。滚动触发的向前读取失败后会施加短暂冷却（`1500 ms`），手动点击**加载更早消息**则会强制重试，且不会提交新的 Agent 回合或重跑定时任务。

Detached Dispatch 的历史记录由目标主机的事件重放负责，并由 `src/nsh-ui/src/dispatchObserver.ts` 独立通过基于游标的 `dispatch_status` 轮询观察，而不是读取控制端本地会话存储。当前没有为 detached job 完成或其他后台生产者实现静默投递策略；这些生产者采用前需要建立各自的准入契约与展示端处理。

## 分层和兼容

任务策略、完成投递结论与未读身份均为增量字段，旧的持久化任务与事件均具备默认读取路径。未知策略字符串会被保留，未知描述符保持可读且可见；任何迁移都不会删除、重置或改写用户输出。

Peer Host 与 Remote Connect 均声明 `background_result_delivery_v1` 能力。在 `src/nsh-ui`（`src/nsh-ui/src/routinesStore.ts` 与 `src/nsh-ui/src/scenes/RoutinesScene.tsx`）中，`routineReportPolicySupported()` 会检查目标对端设备是否具备该能力：当对端较旧、不支持 `background_result_delivery_v1` 时，定时任务编辑器会禁用报告策略选择，且 `create_cron_job` / `update_cron_job` 会省略 `reportPolicy`，其余字段继续通过既有路径保存。不理解新字段的旧消费端仍会收到原始执行内容。

## 验证边界

| 场景 | 验证边界 |
| --- | --- |
| 本地工作区 | Rust 单元/契约测试覆盖可移植运行时判定、增量 DTO、落盘完成/检查点/恢复以及未读契约；`src/nsh-ui` 测试覆盖桌面通知 `quiet`/`pending` 静默与失败去重（`shell-chrome-and-toast.test.tsx`）以及定时任务 `reportPolicy` 持久化（`routines-git-spaces.test.tsx`）。对话记录折叠回执、`decisionUsage` 展示与 `Resync records` 尚未移植到 `src/nsh-ui`。 |
| 远程工作区 | 运行与记录复用现有的执行主机与会话存储归属。真实 SSH 或 Docker 执行需要目标主机实测，本地测试夹具不能替代。 |
| 远程控制 | Rust 契约测试覆盖远端对话历史投影（`remote_connect_contracts.rs`）、Remote Connect 的 `background_result_delivery_v1` 能力声明，以及微信主动投递的静默抑制与错误可见性（`weixin.rs`）。已退役的 `src/web-ui`、`src/mobile-web` 及 1.x relay 浏览器测试套件不再存在；真实 IM 投递未实测。 |
| Peer Device | Rust 契约测试覆盖能力声明。NSH 测试在任务看板和助手定时任务中模拟旧设备，验证编辑器禁用策略选择、创建和更新请求省略 `reportPolicy`，以及切回支持该能力的设备后恢复发送该字段。尚未在真实第二台设备上执行。 |
| Detached Dispatch | `src/nsh-ui/src/dispatchObserver.ts` 通过游标观察目标事件重放，而不读取控制端本地会话存储。Detached job 尚未实现静默投递策略。 |

各模块的针对性验证命令见所属 `AGENTS.md`。配置模型的语义判定准确率仍需针对实际提供商进行评估，解析器与策略测试无法替代。
