# OpenCode 外部集成适配设计

本文定义 OpenCode 开发工具包、Server、ACP、IDE、Web、GitHub、GitLab 和 Slack 如何与 OpenBitFun 对接。它们是
OpenCode 的外部产品入口，不等同于服务插件或 TUI 插件。总体结论见[能力矩阵](opencode-extension-compatibility.md)。
本文区分已交付切片与目标设计：**插件内 `client` 与每实例回环 HTTP/SSE `serverUrl` gateway** 已随受管 Bun Plugin Host
在生产路径交付（`src/apps/extension-host/src/host.ts` / `gateway.ts`、`src/crates/adapters/opencode-plugin-host/src/http.rs` 与
`src/crates/assembly/core/src/plugin_host_http_routes.rs`，共覆盖 37 个 `OpenCodeClientRoute` 路由，详见
[`opencode-extension-compatibility.md`](opencode-extension-compatibility.md#21-当前受管-package-plugin-运行切片) 与第 3.2 节）；
而**所有面向外部的公共产品入口**（外部 SDK、公共 OpenCode Server/OpenAPI/SSE、OpenCode ACP 服务端适配器、IDE 兼容启动器、
Web/attach、GitHub Action、GitLab CI/Duo、Slack 连接器）仍是目标设计，尚未交付（CLI 侧现有 `opencode` ACP profile 仅作为客户端拉起外部
`opencode acp`，不是 OpenCode ACP 服务端兼容入口）。当前可用状态必须由真实生产入口和端到端验证证明。

参考基线与 [`opencode-extension-compatibility.md`](opencode-extension-compatibility.md) 一致，文档目标对齐 OpenCode `v1.18.9`
（提交 `4da7bb44c84e013fa53e9c5d02ac753d1435c81a`）；当前已落地的受管 Bun Plugin Host（`src/apps/extension-host`）实际固定
`@opencode-ai/plugin` 与 `@opencode-ai/sdk` 为 `1.17.18`（`OPENCODE_VERSION = "1.17.18"`）。
核对入口包括 [SDK](https://opencode.ai/docs/sdk/)、[Server](https://opencode.ai/docs/server/)、
[ACP](https://opencode.ai/docs/acp/)、[IDE](https://opencode.ai/docs/ide/)、[Web](https://opencode.ai/docs/web/)、
[GitHub](https://opencode.ai/docs/github)、[GitLab](https://opencode.ai/docs/gitlab/)，以及早期审计快照中记录的
[`@opencode-ai/slack`](https://github.com/anomalyco/opencode/blob/4473fc3c9055046183990a965d68df3db7ea6f62/packages/slack/README.md)（`v1.18.4` 之前快照，立项交付前须按 `v1.18.9` 基线重新核对）。

## 1. 目标与边界

目标是复用 OpenBitFun 已有会话、工具、工作区和远程能力，为真实外部调用方提供必要兼容接口，并明确原始 OpenCode
客户端能否直接连接。

不做以下事情：

- 不把插件 worker 的私有回环 `serverUrl` 暴露成公共 OpenCode Server。
- 不为了运行原始客户端复制整套 OpenCode Agent Runtime、会话存储和产品命令。
- 不把“OpenBitFun 有同类 GitHub/IDE 功能”写成“原始 OpenCode 集成可直接替换”。

## 2. 能力与产品结论

| 外部入口 | OpenCode 依赖 | OpenBitFun 方案 | 兼容结论 |
|---|---|---|---|
| 插件内 `client` | 冻结版本开发工具包方法（当前实现固定 `@opencode-ai/sdk` `1.17.18`） | **已实现（受管 Bun Plugin Host 切片）**：通过每实例回环 HTTP/SSE gateway 转发插件所需方法到现有 OpenBitFun 归属模块（37 个 `OpenCodeClientRoute` 路由），不暴露为公共 Server | 主要适配已交付；未知写操作确定失败 |
| 外部开发工具包 | 完整公开 Client 和错误模型 | 只为有真实消费方的方法提供公共兼容服务 | 按方法主要适配，不宣称全量 |
| Server / OpenAPI / SSE | OpenCode Server、事件和认证 | 显式启动独立兼容服务，复用已有能力服务和平台无关事件投影 | 可逐步适配；不是插件前置条件 |
| ACP | ACP 会话、工具、命令、MCP、权限 | 在现有 ACP 入口转换 OpenCode 可观察字段与错误 | 可主要适配 |
| IDE 扩展 | 终端启动/聚焦、上下文注入、文件引用、`/tui` endpoint | 提供 OpenBitFun IDE 扩展或兼容启动器；只在明确模式开放必要 `/tui` 子集 | 主要能力可做，原扩展直连需单独验收 |
| Web / attach | 完整 Server 协议和共享会话 | 优先使用 OpenBitFun Web/Remote；原始客户端直连进入 Server 兼容项目 | 当前明确降级 |
| GitHub Action / App | `opencode` CLI、事件输入、分支/PR/评论流程 | 提供 OpenBitFun Action/App 和事件到任务的映射 | 提供同类产品能力，不直接运行原 Action |
| GitLab CI / Duo | runner 中的 OpenCode CLI、CI/Duo 事件与回写 | 提供 OpenBitFun CI 模板/触发器和 MR/Issue 回写 | 提供同类产品能力，不冒充 OpenCode CLI |
| Slack | `@opencode-ai/slack`、Socket Mode、线程会话和 OpenCode SDK | 复用 OpenBitFun 会话/消息入口实现独立 Slack 连接器 | 可做原生适配；原包直连依赖 SDK/Server 覆盖 |

## 3. 逻辑与开发视图

```mermaid
flowchart LR
  Client["IDE / SDK / Web / GitHub / GitLab / Slack / ACP"]
  Protocol["入口专用协议适配器"]
  Transport["OpenBitFun 能力服务 / 事件投影"]
  Owners["Session / Workspace / Tool / Permission 等归属模块"]
  Compat["版本化兼容说明与诊断"]

  Client <--> Protocol
  Protocol <--> Transport
  Transport <--> Owners
  Protocol --> Compat
```

| 部分 | 负责 | 不负责 |
|---|---|---|
| 入口专用适配器 | 认证、版本、字段、事件、错误和入口生命周期 | 复制业务状态或直接调用插件进程 |
| 能力服务 / 事件投影 | 提供稳定能力语义和平台无关事件载荷 | 入口认证、HTTP/SSE/WebSocket 连接生命周期、取消、背压或特有协议格式 |
| 归属模块 | 最终会话、工具、权限、工作区和回写状态 | 伪造 OpenCode 未实现行为 |
| 兼容说明 | 列出支持方法、endpoint、事件和降级原因 | 用一个版本号暗示全量兼容 |

插件私有 Client 和公共外部服务可以复用同一组能力处理器，但认证、可见范围、期限和发布承诺必须分开。私有
回环路由的存在不能自动扩张公共协议面。

## 4. 运行与产品体验

### 4.1 显式兼容服务

- 普通 OpenBitFun 启动不因项目 `server` 配置改变监听地址。
- 只有用户选择“OpenCode 协议兼容服务”或某个已安装入口需要时才启动；默认绑定 loopback，并显示地址、认证和兼容版本。
- 未支持 endpoint 返回稳定 `404/501` 和方法级说明；长连接、SSE 和 attach 有连接期限、取消、背压和断线恢复。
- 对外写入方法不得返回伪成功；认证、工作区和权限判断由 OpenBitFun 归属模块执行。

### 4.2 IDE

冻结版 VS Code 扩展的可执行连接契约如下，验收不能只写“启动和 `/tui` 子集”：

| 原扩展行为 | OpenBitFun 适配结论 |
|---|---|
| 创建名为 `opencode` 的终端 | OpenBitFun 原生扩展创建自己的终端；原扩展直连仍要求可寻址的 `opencode` 命令。 |
| 设置 `_EXTENSION_OPENCODE_PORT=<随机端口>`、`OPENCODE_CALLER=vscode` | 显式兼容启动器保留两项环境变量；普通 OpenBitFun 启动不读取并冒充 OpenCode。 |
| 发送 `opencode --port <port>` | 只在用户显式安装同名兼容启动器时可直连；默认不覆盖真实 OpenCode 命令。 |
| 每 200 ms 轮询 `GET /app`，最多 10 次 | 显式兼容服务实现该健康路由和确定错误；OpenBitFun 原生扩展使用自身连接状态。 |
| `POST /tui/append-prompt`，JSON `{ "text": "..." }` | 映射到当前会话输入；无活动会话时返回确定错误，不伪造成功。 |
| 文件引用 `@path#Lx` 或 `@path#Lx-Ly` | 转换到 OpenBitFun 文件/行号上下文，保留工作区相对路径。 |

IDE 产品流程还应提供快速启动/聚焦、新会话、当前选择区或标签页上下文、连接状态和恢复动作。原 OpenCode
扩展只有在上述命令、环境变量、轮询和路由全部通过冻结样例时，才可标记为可直连；否则提供 OpenBitFun 扩展，
不让用户面对无响应按钮。上述 VS Code 契约来源记录自早期审计快照
[`sdks/vscode/src/extension.ts`](https://github.com/anomalyco/opencode/blob/4473fc3c9055046183990a965d68df3db7ea6f62/sdks/vscode/src/extension.ts)（`v1.18.4` 之前提交）；实际交付 IDE 直连兼容前必须对照 `v1.18.9`（`4da7bb44c84e013fa53e9c5d02ac753d1435c81a`）稳定基线重新核对。

### 4.3 GitHub、GitLab 与 Slack

这些入口按“事件进入任务、结果回写外部线程”的产品流程验收：

1. 显示触发来源、仓库/工作区、身份和将要使用的配置。
2. 复用 OpenCode 配置兼容结果和插件能力，但任务由 OpenBitFun Runtime 执行。
3. 分支、提交、PR/MR、Issue、评论或 Slack thread 由对应连接器负责，失败可重试且不重复回写。
4. 文档明确这是 OpenBitFun 集成还是原始 OpenCode 包直连，不能混用兼容结论。

## 5. 版本演进与验证

每个外部入口单独维护已支持的方法、endpoint、事件和认证方式。OpenCode 升级时先比较 OpenAPI/SDK/ACP 与入口
实际调用，再更新相应适配器；不因一个入口需要新字段而修改通用插件主机。

至少验证：

1. 插件私有 Client 与公共服务使用相同业务处理器但不同认证和可见范围。
2. IDE 启动/聚焦、上下文、文件引用、`/tui` 子集和失败恢复。
3. Web/attach 对未支持协议的可解释失败，不出现连接挂起或无限重连。
4. GitHub/GitLab 事件、权限、分支与评论/MR/PR 回写；Slack 线程与会话对应关系。
5. 未知方法、事件、版本和断线不会导致主进程异常、界面卡顿或日志风暴。
6. 原始客户端直连与 OpenBitFun 原生替代分别标记，不能用同类结果代替协议兼容测试。

当前不承诺原始 OpenCode Web/attach、GitHub Action、GitLab runner 或 Slack 包直接连接 OpenBitFun；这些限制需要随
真实入口需求和 Server/SDK 覆盖度逐项重新确认。
