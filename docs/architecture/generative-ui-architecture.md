# 对话可视化与历史 GenUI

## FlowChat 的原生可视化与显式 WebView 通道

桌面和 NSH 手机控制端共用同一套会话视图与能力驱动路由（`RendererCapabilities` + `resolveFigureRenderer`），遵循 **Native-first + Explicit WebView Escape Hatch**：

- **标准生成式 UI 默认走 NSH 原生链路**：`visualize` 默认把 OpenUI 程序（`openui-lang`）写入 v2 会话产物，FlowChat 按来源设备、会话、轮次及 URI 读取封存的修订，通过 NSH 控件、Canvas 和 TextView 展示布局、表单、图表、公式、表格和可交互面板。见[编写示例](../../src/crates/assembly/core/builtin_skills/visualize/references/components.md)。
- **声明式 figure 按白名单走原生渲染**：`NATIVE_FIGURE_KINDS`（`src/nsh-ui/src/visualize/figureSpec.ts`）已覆盖全部 31 种 v1/v2 声明式图表与控件——包括 `NATIVE_CHART_KINDS` 的 23 种图表（`line`、`area`、`bar`、`pie`、`donut`、`scatter`、`sparkline`、`ranking`、`leaderboard`、`rankedList`、`horizontalBar`、`horizontalStackedBar`、`horizontalStackedBar100`、`stackedBar`、`stackedBar100`、`stackedArea`、`funnel`、`waterfall`、`histogram`、`heatmap`、`box-plot`、`boxPlot`、`sankey`，由 `NativeFigure` / `NativeAdvancedCharts` 渲染）以及 8 种交互与专项控件（`table`、`tabs`、`layers`、`calendar`、`simulation`、`request-waterfall`、`flame-chart`、`stack-trace`，由 `NativeFigure` / `NativeSpecialists` 渲染）。交互状态按 `figureKey` 持久化，重挂载不丢失；白名单之外尚未实现原生 renderer 的声明式类型不会误用通用图表替代。
- **自由绘制/动画/小游戏保留显式 WebView escape hatch**：钟摆、粒子、小游戏、交互式 `<canvas>` 或显式 `HtmlView` 在宿主具备 WebView 能力时进入离线受控 WebView（`incognito`、离线 CSP、`FigureMessage` 校验、主题变量原地同步、follow-up 仅写入所属会话草稿）；在无 WebView 能力的阅读端自动降级为可恢复文本的 reference card，并支持「重新生成原生图」。
- **历史兼容**：v1 引用在内存中按严格前缀规范化为 v2 并继续回放；机器人和旧移动中继通道继续使用工作区文件下载。

## NativeUI 卡片（试验）

`NativeUI` 工具接收一个 TSX 模块，由 `openbitfun-native-ui` 在执行端编译为 NSH 卡片工厂并写入工具结果，阅读端在独立的加固沙箱引擎中运行（只开放 `genui.*` 宿主函数，无网络、文件、剪贴板）。卡片组件库为 `openbitfun/genui`（`src/nsh-ui/genui-kit/kit.tsx`）。当前仅 macOS 在 `src/apps/desktop-nsh/native/src/runner/genui_card.rs`（`#[cfg(target_os = "macos")]`）实现了嵌套 `AppView` 卡片，Windows 与 Linux 的 `register_native_cards()` 均固定返回 `false`（不支持）。在当前固定版本 NSH v0.11.1（`=0.11.1`）上，macOS 桌面端仍延续自 NSH 0.7.1 时期（同一进程中第二个嵌入引擎绘制位置错误）引入的默认关闭门控（需设置 `OPENBITFUN_NATIVE_UI_CARDS=1` 开启用于验证），`NativeUI` 工具也不在默认工具集中；不可用或未开启时（包括 Windows/Linux）卡片显示标题、说明和源码。

## 早期 visualize 会话产物

启用内置 `visualize` 技能的会话可以通过普通 Write 生成 HTML。模型在回复里用单独一段 Markdown 链接引用 `openbitfun://current-session/artifacts/visualizations/<slug>.html`，链接文字提供纯文本摘要。组件输入及示例见[技能契约](../../src/crates/assembly/core/builtin_skills/visualize/references/components.md)。

FlowChat 按会话、轮次和子 Agent 身份查找该段文字之前最后一次成功的对应 Write。历史呈现使用工具调用中已记录的 HTML，并对照 Write 结果的 UTF-8 长度；同名文件的后续修改不会改变此前回复。已有 Write 记录可用 bytes_written 校验，新结果另外包含 content_bytes，支持重复写入相同内容时的校验。记录缺失、传输截断或格式未知时保留文字摘要并说明交互不可用。读取记录不需要沿链接打开文件或访问控制端的工作区。无图形渲染的入口可以呈现原有 Markdown。

版本 1 使用惰性 HTML 模板解析声明式 figure，用产品自带的图表运行时呈现已校验的数据，普通 HTML 使用禁用脚本的隔离文档。筛选和所选行属于当前阅读设备的视图偏好，按来源设备、会话、回复和写入记录保存。追问由阅读者加入输入框，阅读者可以修改和发送。旧的 GenerativeUI 工具已退出注册表、智能体默认工具、能力搜索及组件库设置。历史记录保留原有 schema 和组件库版本，直接调用和 CallDeferredTool 的旧消息均按只读方式回放。当前运行时使用通用工具参数事件；旧主机发送或日志中保存的 GenUIStream 仍可解码。打开历史消息不会向模型提交修复请求。

## 旧版 OpenUI 只读回放

旧会话中的 `GenerativeUI` 与 `CallDeferredTool` 记录仍使用原来的工具标识、源码、组件库版本和已保存的状态。FlowChat 遇到这类消息才加载 OpenUI 阅读器；未知版本保留原始内容。历史 HTML、SVG 和嵌入的 HtmlView 提取可恢复的文字。已保存的 YouTube 视频以链接回放，打开消息时不启动第三方播放器。旧展厅、宿主图搜、地名查询、路线查询和 MCP 提供器均已退役。旧控制端向新版 Peer 请求该提供器时收到明确的退役原因。

NSH 使用项目内的 OpenUI Lang 阅读器解析旧记录，包括状态、组件位置参数和动作。组件签名由 scripts/generate-genui-contract.mjs 生成。已保存的卡片操作使用对应会话的输入通道。
