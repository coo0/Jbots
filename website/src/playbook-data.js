const DEFAULT_HERO = {
  kickerZh: 'OpenBitFun 2.0 使用指南 · Playbook',
  kickerEn: 'OpenBitFun 2.0 User Handbook',
  titleZh: '原生级速度，让 AI 贯穿你的项目、终端与每一台设备',
  titleEn: 'Native speed for AI across your projects, terminals, and devices',
  subtitleZh: '基于原生 NSH 架构与 OpenBitFun Link 互联引擎——无论是在桌面端写代码、连上 SSH / Docker / WSL 远程开发、用 Git Worktree 并行推进，还是出门用手机应用、浏览器（super.openbitfun.com）或聊天机器人随时操控电脑与远程桌面，这里按真实工作场景整理了全部功能与设置。',
  subtitleEn: 'Built on the native NSH engine and OpenBitFun Link—whether you are shipping code on desktop, working inside SSH/Docker/WSL environments, running parallel Git worktrees, or controlling your machines and Remote Desktop from the phone app, browser (super.openbitfun.com), or chat bots—find clear entry paths, workflows, and copy-ready prompts.',
  quickQueriesZh: ['配置模型与 API', '远程 SSH 工作区', '多设备与远程桌面', 'Git Worktree 并行', 'Skills 与 MCP', 'CLI 终端模式'],
  quickQueriesEn: [
    'Configure models',
    'SSH remote workspace',
    'Multi-device & Remote Desktop',
    'Git worktrees',
    'Skills & MCP',
    'CLI & TUI',
  ],
};

const DEFAULT_GETTING_STARTED = [
  {
    id: 'connect-models',
    step: 1,
    titleZh: '连接顺手的模型服务',
    titleEn: 'Connect your go-to AI models',
    descriptionZh: '在「设置 → 设备 → 模型」里按供应商连接配置 API Key 或网关，选定主力模型（深度推理编码）和快速模型（标题、轻量辅助与筛选），也可按需配置模型池与独立生图服务。',
    descriptionEn: 'Open Settings → Device → Models to connect your providers, pick a Primary model for deep work and a Fast model for lightweight tasks, and optionally add model pools or image generation.',
    capabilityId: 'setting.ai.models',
    actionLabelZh: '查看模型配置指南',
    actionLabelEn: 'Model setup guide',
  },
  {
    id: 'open-project',
    step: 2,
    titleZh: '打开本地或远程项目',
    titleEn: 'Open a local or remote project',
    descriptionZh: '从侧边栏「+」打开本机目录，或一键连上 SSH 服务器、Docker 容器与 WSL；在「项目资源」页可为不同仓库单独指定默认模型与关联目录，并按名称或创建时间排序工作区。',
    descriptionEn: 'Click + in the sidebar to open a local folder, SSH host, Docker container, or WSL distro—then tailor per-project models and linked folders in Project Resources and sort sidebar workspaces.',
    capabilityId: 'feature.projects',
    actionLabelZh: '了解项目与工作区',
    actionLabelEn: 'Explore workspaces',
  },
  {
    id: 'start-ai-session',
    step: 3,
    titleZh: '选对四种模式，用 @、/ 与白板协作',
    titleEn: 'Pick a mode and collaborate with @, /, and Whiteboard',
    descriptionZh: '轻快迭代选「极简」，规划编码选「标准」，多 Agent 攻坚选「极致」，造 Mini App 或扩展工作台选「创造」；另有深度审查、深度研究、论文写作、电脑操作与个人助理等专项模式，支持 @ 挂载上下文、/goal 持续推进与会话白板。',
    descriptionEn: 'Use Minimal for fast iteration, Standard for plan-and-verify coding, Ultimate for multi-agent work, or Creative for Mini Apps—plus Deep Review, Deep Research, Paper Writing, Computer Use, and Personal Assistants, with @ context, /goal runs, and Excalidraw Whiteboard.',
    capabilityId: 'feature.ai-assistant',
    actionLabelZh: '掌握会话与模式技巧',
    actionLabelEn: 'Master AI sessions',
  },
  {
    id: 'review-diff-terminal',
    step: 4,
    titleZh: '分栏看 Diff、跑终端、管多仓 Git 与深度评审',
    titleEn: 'Review diffs, run terminals, manage Git & run Deep Review',
    descriptionZh: '在会话旁并排对照每处代码改动、按轮次回滚快照，按 ⌃` / Ctrl+` 打开内置终端，在多仓库 Git 工作台整理提交，并用多 Agent Deep Review 把关代码质量。',
    descriptionEn: 'Inspect edits side by side with per-turn rollback, press ⌃` / Ctrl+` for the integrated terminal, manage changes in the multi-repo Git workbench, and verify quality with multi-agent Deep Review.',
    capabilityId: 'feature.files-editor',
    actionLabelZh: '查看编辑与审阅流程',
    actionLabelEn: 'Editing & diff review',
  },
  {
    id: 'multi-device-handoff',
    step: 5,
    titleZh: '登录同一账号，跨电脑、手机、浏览器与机器人协同',
    titleEn: 'Sign in once across computers, phone, browser & bots',
    descriptionZh: '在电脑、CLI 守护进程、2.0 原生手机应用（iOS / Android / 鸿蒙）或浏览器（super.openbitfun.com）登录同一账号，即经端到端加密 OpenBitFun Link 自动互联——切设备像切标签页，还可开启低延迟远程桌面、接入微信/飞书/Telegram 机器人或离线派发任务。',
    descriptionEn: 'Sign in with the same account on desktop, CLI daemon, the 2.0 phone app (iOS / Android / HarmonyOS), or browser (super.openbitfun.com) to connect automatically over end-to-end encrypted OpenBitFun Link—switch computers like tabs, open low-latency Remote Desktop, host WeChat/Feishu/Telegram bots, or dispatch offline jobs.',
    capabilityId: 'feature.remote-connect',
    actionLabelZh: '打通多设备与远控',
    actionLabelEn: 'Set up multi-device Link',
  },
];

const DEFAULT_SCENARIOS = [
  {
    id: 'daily-coding-and-review',
    titleZh: '日常编码、白板推演、多仓 Git 与 PR 深度评审',
    titleEn: 'Daily coding, Whiteboard, multi-repo Git & Deep Review',
    descriptionZh: '用 @ 圈定代码上下文并用会话白板理清架构，在分栏编辑器里逐文件审阅快照与 Diff，在多仓库 Git 工作台生成规范提交，再用 Deep Review 检查潜在隐患与失败 CI 日志。',
    descriptionEn: 'Scope context with @ and sketch architecture on the session Whiteboard, inspect per-turn snapshots and diffs side by side, commit from the multi-repo Git workbench, and run Deep Review on branches or PRs.',
    capabilityIds: ['feature.ai-assistant', 'feature.files-editor', 'feature.git', 'feature.code-review'],
  },
  {
    id: 'remote-server-and-containers',
    titleZh: '代码在远端服务器或容器里（SSH / Docker / WSL）',
    titleEn: 'Code lives on a server or container (SSH, Docker & WSL)',
    descriptionZh: '本机只负责原生流畅界面，文件树、FlashGrep 加速搜索、拖拽上传附件、终端和智能体命令全部在目标服务器或容器中原生运行，还能一键把远端开发端口转发回本地浏览器预览。',
    descriptionEn: 'Keep a snappy local UI while file browsing, FlashGrep search indexing, drag-and-drop staging, terminals, and agent tools run natively on your SSH host, Docker container, or WSL distro—complete with port forwarding.',
    capabilityIds: ['feature.remote-workspaces', 'feature.terminal', 'feature.browser'],
  },
  {
    id: 'choose-right-remote-mode',
    titleZh: '离开工位或多台电脑：远程开发、Fleet 协同、远程桌面与离线派发怎么选？',
    titleEn: 'Away from your desk or multi-machine: which remote workflow fits?',
    descriptionZh: '项目在服务器上选「远程工作区」；离开工位用原生手机应用、浏览器（super.openbitfun.com）或聊天机器人盯进度、开低延迟远程桌面选「Remote Connect」；一个输入框跨多台同账号电脑协同查文件/跑命令/共享模型选「Fleet 多设备协同」；把大任务丢给常开主机跑完再同步选「Detached Dispatch 离线派发」。',
    descriptionEn: 'Use Remote Workspaces for SSH/Docker/WSL code, Remote Connect for the phone app, browser (super.openbitfun.com), chat bots, and low-latency Remote Desktop, Fleet to coordinate files/commands/models across online devices in one chat, or Detached Dispatch for offline background jobs.',
    capabilityIds: ['feature.remote-connect', 'feature.fleet', 'feature.detached-dispatch', 'feature.remote-workspaces'],
  },
  {
    id: 'parallel-agents-and-worktrees',
    titleZh: '多角色子智能体 + Git Worktree 并行推进',
    titleEn: 'Parallel subagents + isolated Git worktrees',
    descriptionZh: '同时推进修 Bug 和写新功能？给会话绑定独立 Worktree 避免分支打架，再让主智能体并行委派探索、编码与审查子智能体协同提速。',
    descriptionEn: 'Run multiple features or bugfixes on the same repo without branch collisions using Git worktrees, while the primary agent fans out research, coding, and review subagents.',
    capabilityIds: ['feature.agents', 'feature.git', 'setting.workspace.worktrees'],
  },
  {
    id: 'migrate-and-extend',
    titleZh: '无缝兼容 7 大 AI 工具生态并扩展 Skills 与 MCP',
    titleEn: 'Bring your Claude Code, Codex & 7-tool setup with Skills & MCP',
    descriptionZh: '一键发现并导入 Claude Code、Codex、OpenCode、Cursor、DeepSeek Harness、Pi 与 Zcode 的历史会话、Skills、MCP 与 Hooks，在独立分支安全续聊并按项目扩展工具流。',
    descriptionEn: 'Discover and import sessions, Skills, MCP servers, and Hooks from Claude Code, Codex, OpenCode, Cursor, DeepSeek Harness, Pi, and Zcode—continuing safely on independent branches.',
    capabilityIds: ['feature.ecosystem-compatibility', 'feature.skills', 'setting.tools.mcp', 'setting.tools.automation'],
  },
  {
    id: 'cli-and-scheduled-work',
    titleZh: '纯终端 CLI/TUI、本地 Web 访问与全天候定时任务',
    titleEn: 'Terminal-native CLI/TUI, local Web UI & quiet Routines',
    descriptionZh: '在终端输入 openbitfun 开启全屏 TUI、用 openbitfun web 开启浏览器访问，或用 exec 写进脚本。配合后台 daemon、个人助理与支持静默策略的定时任务，定期巡检仓库并只在异常时提醒。',
    descriptionEn: 'Run openbitfun for the interactive TUI, openbitfun web for browser access, or exec in scripts. Pair daemon, Personal Assistants, and Routines with quiet delivery policies for unattended checks.',
    capabilityIds: ['feature.cli-tui', 'feature.tasks-automation', 'feature.personal-assistants'],
  },
];

export const DEFAULT_DIRECTORY_GROUPS = [
  {
    id: 'start-workspace',
    kind: 'feature',
    order: 1,
    titleZh: '起步、导航与工作区',
    titleEn: 'Getting started, navigation & workspaces',
    descriptionZh: '从首页总览、资源库、全局搜索、分栏工作台到多目录项目资源管理，快速熟悉 OpenBitFun 2.0 的日常动线。',
    descriptionEn: 'Learn your way around Home, Library, Global Search, the split-pane workbench, and per-project workspace management.',
  },
  {
    id: 'ai-collaboration',
    kind: 'feature',
    order: 2,
    titleZh: 'AI 会话、模式与角色分工',
    titleEn: 'AI sessions, modes & specialized agents',
    descriptionZh: '掌握极简/标准/极致/创造与专项模式、会话白板、上下文引用、并行子智能体与长期个人助理。',
    descriptionEn: 'Master Minimal, Standard, Ultimate, Creative, and specialist modes, Whiteboard, rich context, parallel subagents, and personal assistants.',
  },
  {
    id: 'coding-workbench',
    kind: 'feature',
    order: 3,
    titleZh: '编码、终端、Git 与代码评审',
    titleEn: 'Coding, terminal, CLI, Git & review',
    descriptionZh: '围绕代码编辑、多格式文档预览、内置终端、独立 CLI/TUI、多仓库 Git 与 Worktree、PR 深度评审与内置浏览器构建完整闭环。',
    descriptionEn: 'Edit files, preview docs and PDFs, run shells or the standalone CLI/TUI, manage multi-repo Git and worktrees, run Deep Review, and inspect pages.',
  },
  {
    id: 'remote-devices',
    kind: 'feature',
    order: 4,
    titleZh: '远程开发与多设备协同',
    titleEn: 'Remote development & multi-device control',
    descriptionZh: '覆盖 SSH/Docker/WSL 远程工作区、OpenBitFun Link 多端互联（手机/浏览器/机器人）、低延迟远程桌面、Fleet 多机协同与离线任务派发。',
    descriptionEn: 'Cover SSH/Docker/WSL remote workspaces, OpenBitFun Link across phone/browser/bots, low-latency Remote Desktop, Fleet coordination, and Detached Dispatch.',
  },
  {
    id: 'skills-automation',
    kind: 'feature',
    order: 5,
    titleZh: '技能扩展、自动化与工作洞察',
    titleEn: 'Skills, automation, Computer Use & insights',
    descriptionZh: '用可复用 Skills、支持静默报告的定时任务、受控浏览器与桌面操作以及工作洞察持续提效。',
    descriptionEn: 'Extend agents with reusable Skills, Routines with quiet delivery policies, authorized browser/desktop control, and retrospective Insights.',
  },
  {
    id: 'creative-companion',
    kind: 'feature',
    order: 6,
    titleZh: '应用创作、发布与桌面伴侣',
    titleEn: 'Creative apps, publishing & companions',
    descriptionZh: '一句话创作 Mini Apps 与对话可视化图表、通过智能体发布 Pages 网页，以及在桌面摆放像素伙伴与实时小卡片。',
    descriptionEn: 'Build Mini Apps and chat visualizations, publish Pages through your agent, and keep a pixel companion or live cards on your desktop.',
  },
  {
    id: 'settings-ai',
    kind: 'setting',
    order: 1,
    titleZh: '模型、会话、记忆与权限',
    titleEn: 'Models, sessions, memory & permissions',
    descriptionZh: '在「设备」作用域下配置模型供应商与模型池、审批权限与规则、工具执行与并发、会话默认行为、任务模型及长期记忆。',
    descriptionEn: 'Under Settings → Device, configure model providers and pools, permission rules, execution concurrency, session defaults, task models, and memory.',
  },
  {
    id: 'settings-tools',
    kind: 'setting',
    order: 2,
    titleZh: '工具协议、外部导入与自动化设置',
    titleEn: 'MCP, ACP, external import & automation',
    descriptionZh: '在「设备」作用域下配置 MCP 服务器、ACP 外部智能体、7 大工具外部导入、网络搜索、快捷操作与事件 Hooks、浏览器/桌面控制与本机 HTTP 外部控制。',
    descriptionEn: 'Under Settings → Device, configure MCP servers, ACP agents, Import from other tools, Web search, Quick actions & Hooks, Browser/Desktop control, and local HTTP control.',
  },
  {
    id: 'settings-dev',
    kind: 'setting',
    order: 3,
    titleZh: '编辑器、终端与 Git 工作树设置',
    titleEn: 'Editor, terminal & Git worktree settings',
    descriptionZh: '在「设备」作用域下调整编辑器排版、默认终端 Shell、FlashGrep 工作区搜索索引、Git 提交署名与隔离 Worktree 策略。',
    descriptionEn: 'Under Settings → Device, tune editor formatting, default terminal shell, FlashGrep workspace search indexing, Git attribution, and worktrees.',
  },
  {
    id: 'settings-app',
    kind: 'setting',
    order: 4,
    titleZh: '外观主题、输入快捷键与应用偏好',
    titleEn: 'Appearance, input, shortcuts & app behavior',
    descriptionZh: '在「偏好设置」作用域下定制 9 套内置主题、全局字号、左侧导航栏固定项、输入发送策略、键盘快捷键、桌面形象/小卡片与通用行为。',
    descriptionEn: 'Under Settings → Preferences, customize 9 built-in themes, font size, left sidebar pins, input policies, keyboard shortcuts, desktop avatar/cards, and general behavior.',
  },
  {
    id: 'settings-data',
    kind: 'setting',
    order: 5,
    titleZh: '用量统计、归档历史与诊断维护',
    titleEn: 'Usage statistics, archives & diagnostics',
    descriptionZh: '在「设备」作用域下查看活动日历与用量统计、管理文件快照存储空间、跨工作区检索已归档会话，以及导出诊断包与迁移配置。',
    descriptionEn: 'Under Settings → Device, inspect activity & usage, clean snapshot storage, search archived sessions across workspaces, export diagnostics, and transfer settings.',
  },
];

const DEFAULT_CAPABILITY_META = {
  'feature.home-search': {
    directoryGroupId: 'start-workspace',
    order: 10,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '左侧边栏顶部「搜索」（⌘K / Ctrl+K）、「首页」与「资源库」；左下角账号/设备菜单可切换「紧凑模式」',
    entryPathEn: 'Top of the left sidebar: Search (⌘K / Ctrl+K), Home, and Library; bottom-left account/device menu for Compact mode',
    relatedIds: [
      'setting.application.appearance',
      'setting.application.shortcuts',
      'feature.projects',
      'feature.ai-assistant',
    ],
  },
  'feature.projects': {
    directoryGroupId: 'start-workspace',
    order: 11,
    shortcut: '⌘O / Ctrl+O',
    entryPathZh: '左侧边栏工作区旁「+」（打开项目 / 新建项目），或悬停项目行打开「项目资源」与工作区文件（桌面菜单 ⌘O / Ctrl+O）',
    entryPathEn: 'Click + in the left sidebar to open or create a project, hover a project row for Project Resources and files, or press ⌘O / Ctrl+O',
    relatedIds: [
      'feature.home-search',
      'feature.remote-workspaces',
      'setting.workspace.session',
      'setting.workspace.worktrees',
    ],
  },
  'feature.ai-assistant': {
    directoryGroupId: 'ai-collaboration',
    order: 20,
    shortcut: '⌘N / Ctrl+N',
    entryPathZh: '在左侧边栏项目行点击「新建会话」，或按 ⌘N / Ctrl+N（网页端 Alt+N）直接发起新会话',
    entryPathEn: 'Click New session beside any project in the sidebar, or press ⌘N / Ctrl+N (Alt+N on web) to start a new session',
    relatedIds: ['feature.agents', 'setting.ai.models', 'setting.ai.permissions', 'setting.ai.memory'],
  },
  'feature.agents': {
    directoryGroupId: 'ai-collaboration',
    order: 21,
    entryPathZh: '左侧导航栏「资源库 → 智能体」或「首页 → 智能体」（也可按 ⌘K / Ctrl+K 搜索「打开智能体」；项目专属子智能体亦可在「项目资源」管理）',
    entryPathEn: 'Left Sidebar → Library → Agents or Home → Agents (or press ⌘K / Ctrl+K and search "Open agents"; project-scoped subagents also live in Project Resources)',
    relatedIds: ['feature.ai-assistant', 'setting.tools.execution', 'feature.skills', 'setting.tools.acp'],
  },
  'feature.personal-assistants': {
    directoryGroupId: 'ai-collaboration',
    order: 22,
    entryPathZh: '左侧导航栏「资源库 → 助理」或「首页 → 助理」（也可点侧边栏「+」新建个人助理，或在「偏好设置 → 外观 → 左侧导航栏」固定入口）',
    entryPathEn: 'Left Sidebar → Library → Assistants or Home → Assistants (or click + in the sidebar to create one, or pin Assistants in Preferences → Appearance → Left sidebar)',
    relatedIds: ['feature.ai-assistant', 'feature.tasks-automation', 'setting.ai.memory', 'feature.remote-connect'],
  },
  'feature.files-editor': {
    directoryGroupId: 'coding-workbench',
    order: 30,
    shortcut: '⌘F / Ctrl+F',
    entryPathZh: '点击工作区文件标签或悬停项目行打开文件树，也可按 ⌘K / Ctrl+K 搜索「打开文件」（编辑器内 ⌘F / Ctrl+F 查找、⌘S / Ctrl+S 保存、⌃G / Ctrl+G 跳转行）',
    entryPathEn: 'Open the Files panel in your workspace or press ⌘K / Ctrl+K → Open files (in editor: ⌘F / Ctrl+F Find, ⌘S / Ctrl+S Save, ⌃G / Ctrl+G Go to line)',
    relatedIds: ['setting.application.development', 'feature.git', 'feature.code-review', 'setting.workspace.session'],
  },
  'feature.terminal': {
    directoryGroupId: 'coding-workbench',
    order: 31,
    shortcut: '⌃` / Ctrl+`',
    entryPathZh: '按快捷键 ⌃` / Ctrl+`，或在工作区面板打开「终端」（文件树任意目录右键也可「在此新建终端」）',
    entryPathEn: 'Press ⌃` / Ctrl+`, open Terminal in the workspace pane, or right-click any folder for New terminal here',
    relatedIds: ['setting.application.terminal', 'feature.cli-tui', 'feature.remote-workspaces', 'feature.files-editor'],
  },
  'feature.cli-tui': {
    directoryGroupId: 'coding-workbench',
    order: 32,
    shortcut: 'openbitfun',
    entryPathZh: '在系统终端运行 `openbitfun` 进入交互式 TUI、`openbitfun web` 开启浏览器访问，或运行 `openbitfun exec "..."` 执行单次任务（源码安装：`pnpm run cli:install`）',
    entryPathEn: 'Run `openbitfun` for the interactive TUI, `openbitfun web` for browser access, or `openbitfun exec "..."` for non-interactive runs (from source: `pnpm run cli:install`)',
    relatedIds: ['feature.terminal', 'feature.detached-dispatch', 'feature.remote-connect', 'setting.tools.acp'],
  },
  'feature.git': {
    directoryGroupId: 'coding-workbench',
    order: 33,
    entryPathZh: '打开工作区侧栏「Git」多仓库工作台、在 AI 会话中直接下达 Git 指令、CLI 输入 `/diff`，或在「设置 → 设备 → 工作区与 Git」管理 Worktrees',
    entryPathEn: 'Open the multi-repo Git workbench in the side pane, ask your agent in chat, run `/diff` in CLI, or configure Worktrees in Settings → Device → Workspaces and Git',
    relatedIds: ['setting.workspace.worktrees', 'feature.code-review', 'feature.files-editor', 'feature.terminal'],
  },
  'feature.code-review': {
    directoryGroupId: 'coding-workbench',
    order: 34,
    entryPathZh: '在 AI 会话中直接发起 Deep Review 或贴入 PR 编号/链接（也可在拉取请求面板一键启动只读审查）；评审并发容量在「设置 → 设备 → 执行」调整',
    entryPathEn: 'Ask for Deep Review or paste a PR number/URL in chat (or start a read-only review from the Pull Requests panel); tune review concurrency in Settings → Device → Execution',
    relatedIds: ['feature.git', 'feature.files-editor', 'setting.tools.execution', 'feature.agents'],
  },
  'feature.browser': {
    directoryGroupId: 'coding-workbench',
    order: 35,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '按 ⌘K / Ctrl+K 搜索「打开浏览器」或在会话右侧辅助面板切换到「浏览器」（拾取网页元素时按 Esc 退出）',
    entryPathEn: 'Press ⌘K / Ctrl+K and search "Open browser", or open Browser in the session side pane (press Esc to exit Element Picker)',
    relatedIds: [
      'feature.computer-use',
      'setting.tools.browser-control',
      'setting.tools.web-search',
      'feature.remote-workspaces',
    ],
  },
  'feature.remote-workspaces': {
    directoryGroupId: 'remote-devices',
    order: 40,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '左侧边栏「会话」旁点击 +（添加项目）或按 ⌘K / Ctrl+K → 新建项目 → 选择 SSH / 容器 / WSL',
    entryPathEn: 'Click + beside Sessions in the left sidebar (or press ⌘K / Ctrl+K → New project) → Choose SSH, Container, or WSL',
    relatedIds: ['feature.projects', 'feature.terminal', 'feature.remote-connect', 'feature.detached-dispatch'],
  },
  'feature.remote-connect': {
    directoryGroupId: 'remote-devices',
    order: 41,
    entryPathZh: '设置 (⌘, / Ctrl+,) → 账号 → 设备与聊天应用，或点击左侧边栏左下角设备状态按钮',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Account → Devices and chat apps, or click the device status button at the bottom-left of the sidebar',
    relatedIds: ['feature.remote-workspaces', 'feature.detached-dispatch', 'setting.application.general'],
  },
  'feature.detached-dispatch': {
    directoryGroupId: 'remote-devices',
    order: 42,
    entryPathZh: '聊天输入框底部「这个任务在哪运行」目标菜单（默认「本机」），或「设置 → 账号 → 设备与聊天应用」',
    entryPathEn: 'Run-target menu ("Where this task runs", default "This computer") below the chat input, or Settings → Account → Devices and chat apps',
    relatedIds: ['feature.fleet', 'feature.remote-connect', 'feature.remote-workspaces', 'feature.git'],
  },
  'feature.fleet': {
    directoryGroupId: 'remote-devices',
    order: 43,
    entryPathZh: '在左侧边栏直接展开同账号下的各台在线设备，或在任意会话输入框用自然语言指挥智能体跨设备协同',
    entryPathEn: 'Expand online same-account devices directly in the left sidebar, or ask your agent in any chat to coordinate across machines',
    relatedIds: [
      'feature.detached-dispatch',
      'feature.remote-connect',
      'feature.computer-use',
      'feature.projects',
      'feature.ai-assistant',
    ],
  },
  'feature.skills': {
    directoryGroupId: 'skills-automation',
    order: 50,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '左侧导航栏「资源库 → 技能」或「首页 → 技能」（也可按 ⌘K / Ctrl+K 搜索「打开技能」；项目级技能亦可在「项目资源」管理）',
    entryPathEn: 'Left Sidebar → Library → Skills or Home → Skills (or press ⌘K / Ctrl+K for Open skills; project-scoped Skills also live in Project Resources)',
    relatedIds: ['feature.agents', 'feature.projects', 'feature.ecosystem-compatibility', 'setting.application.appearance'],
  },
  'feature.tasks-automation': {
    directoryGroupId: 'skills-automation',
    order: 51,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '左侧边栏或手机底部导航「定时任务（Routines）」，也可按 ⌘K / Ctrl+K 搜索「定时任务」',
    entryPathEn: 'Select Routines in the left sidebar or phone tab bar, or press ⌘K / Ctrl+K and search "Routines"',
    relatedIds: ['feature.personal-assistants', 'feature.projects', 'setting.tools.automation'],
  },
  'feature.computer-use': {
    directoryGroupId: 'skills-automation',
    order: 52,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 浏览器与桌面控制',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Browser and desktop control',
    relatedIds: [
      'feature.browser',
      'setting.tools.desktop-control',
      'setting.tools.browser-control',
      'setting.tools.execution',
    ],
  },
  'feature.insights': {
    directoryGroupId: 'skills-automation',
    order: 53,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 活动与用量 → 会话洞察（或按 ⌘K / Ctrl+K 搜索「洞察」）',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Activity & usage → Insights (or press ⌘K / Ctrl+K and search "Insights")',
    relatedIds: ['setting.data.usage', 'setting.application.appearance', 'feature.ai-assistant'],
  },
  'feature.miniapps': {
    directoryGroupId: 'creative-companion',
    order: 60,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '左侧导航栏「资源库 → 空间」或「首页 → 小应用」，也可按 ⌘K / Ctrl+K 搜索「打开 Mini Apps」（常用小应用可固定到侧边栏）',
    entryPathEn: 'Left Sidebar → Library → Spaces or Home → Mini Apps, or press ⌘K / Ctrl+K → Open Mini Apps (pin favorites to the sidebar)',
    relatedIds: ['feature.generative-ui', 'feature.pages', 'setting.application.appearance'],
  },
  'feature.generative-ui': {
    directoryGroupId: 'creative-companion',
    order: 61,
    entryPathZh: '在启用 visualize 的会话中描述要查看的数据与交互。',
    entryPathEn: 'Describe the data and interaction in a chat with visualize enabled.',
    relatedIds: ['feature.ai-assistant', 'feature.miniapps'],
  },
  'feature.pages': {
    directoryGroupId: 'creative-companion',
    order: 62,
    shortcut: '⌘K / Ctrl+K',
    entryPathZh: '登录账号后，在桌面端或 CLI 会话中直接让智能体发布、更新、回滚与管理 Pages（通过 `PageManage` 工具）',
    entryPathEn: 'After signing in, ask the agent in desktop or CLI chat to publish, update, roll back, and manage Pages (via `PageManage`)',
    relatedIds: ['feature.remote-connect', 'feature.miniapps', 'feature.generative-ui'],
  },
  'feature.voice-input': {
    directoryGroupId: 'creative-companion',
    order: 63,
    entryPathZh: '当前 OpenBitFun 2.0 原生 NSH 界面未开放本地离线语音听写与实时语音通话入口（模型语音识别槽位见「设置 → 设备 → 模型」）',
    entryPathEn: 'Local offline dictation and the 1.x realtime voice dock are not exposed in the OpenBitFun 2.0 NSH UI (speech-recognition model slot: Settings → Device → Models)',
    relatedIds: ['setting.application.input', 'setting.application.pet', 'feature.desktop-pet', 'feature.ai-assistant'],
  },
  'feature.desktop-pet': {
    directoryGroupId: 'creative-companion',
    order: 65,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 桌面形象（桌面小卡片亦可在「资源库 → 空间 → 卡片」查看）',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → Desktop avatar (Desktop cards also appear in Library → Spaces → Cards)',
    relatedIds: ['setting.application.pet', 'feature.voice-input'],
  },
  'setting.ai.models': {
    directoryGroupId: 'settings-ai',
    order: 10,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 模型',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Models',
    relatedIds: ['feature.ai-assistant', 'setting.ai.permissions', 'setting.tools.execution', 'setting.data.usage'],
  },
  'setting.ai.permissions': {
    directoryGroupId: 'settings-ai',
    order: 11,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 权限',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Permissions',
    relatedIds: ['setting.tools.execution', 'setting.ai.models', 'feature.ai-assistant', 'feature.remote-connect'],
  },
  'setting.tools.execution': {
    directoryGroupId: 'settings-ai',
    order: 12,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 执行',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Execution',
    relatedIds: [
      'setting.ai.permissions',
      'feature.agents',
      'setting.tools.browser-control',
      'setting.tools.desktop-control',
      'feature.generative-ui',
    ],
  },
  'setting.workspace.session': {
    directoryGroupId: 'settings-ai',
    order: 13,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 会话与记忆（FlashGrep 工作区搜索位于：设备 → 工作区与 Git）',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Sessions and memory (FlashGrep workspace search: Device → Workspaces and Git)',
    relatedIds: ['setting.ai.memory', 'feature.ai-assistant', 'feature.files-editor', 'feature.remote-workspaces'],
  },
  'setting.ai.memory': {
    directoryGroupId: 'settings-ai',
    order: 14,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 会话与记忆（记忆区块）',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Sessions and memory (Memory section)',
    relatedIds: ['setting.workspace.session', 'feature.ai-assistant', 'setting.ai.models'],
  },
  'setting.tools.mcp': {
    directoryGroupId: 'settings-tools',
    order: 20,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → MCP 服务器',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → MCP servers',
    relatedIds: ['feature.ai-assistant', 'setting.tools.execution', 'feature.ecosystem-compatibility', 'feature.skills'],
  },
  'setting.tools.automation': {
    directoryGroupId: 'settings-tools',
    order: 21,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 执行（快捷操作与 Agent Hooks 区块）',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Execution (Quick actions & Agent Hooks sections)',
    relatedIds: ['feature.tasks-automation', 'feature.ecosystem-compatibility', 'feature.git', 'setting.ai.permissions'],
  },
  'setting.tools.web-search': {
    directoryGroupId: 'settings-tools',
    order: 22,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 网络搜索',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Web search',
    relatedIds: ['feature.browser', 'feature.ai-assistant', 'setting.tools.mcp'],
  },
  'setting.tools.acp': {
    directoryGroupId: 'settings-tools',
    order: 23,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → ACP 外部智能体',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → ACP external agents',
    relatedIds: [
      'feature.ecosystem-compatibility',
      'setting.workspace.session',
      'feature.remote-workspaces',
      'setting.ai.permissions',
    ],
  },
  'feature.ecosystem-compatibility': {
    directoryGroupId: 'settings-tools',
    order: 24,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 从其他工具导入',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Import from other tools',
    relatedIds: ['feature.skills', 'setting.tools.mcp', 'setting.tools.automation', 'setting.tools.acp'],
  },
  'setting.tools.browser-control': {
    directoryGroupId: 'settings-tools',
    order: 25,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 浏览器与桌面控制',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Browser and desktop control',
    relatedIds: ['feature.browser', 'setting.tools.desktop-control', 'feature.computer-use', 'setting.tools.execution'],
  },
  'setting.tools.desktop-control': {
    directoryGroupId: 'settings-tools',
    order: 26,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 浏览器与桌面控制',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Browser and desktop control',
    relatedIds: [
      'feature.computer-use',
      'setting.tools.browser-control',
      'setting.ai.permissions',
      'setting.tools.execution',
    ],
  },
  'setting.application.development': {
    directoryGroupId: 'settings-dev',
    order: 30,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 编辑器',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Editor',
    relatedIds: [
      'feature.files-editor',
      'setting.application.appearance',
      'setting.application.shortcuts',
      'setting.application.terminal',
    ],
  },
  'setting.application.terminal': {
    directoryGroupId: 'settings-dev',
    order: 31,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 终端',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Terminal',
    relatedIds: [
      'feature.terminal',
      'setting.application.development',
      'setting.application.shortcuts',
      'feature.remote-workspaces',
    ],
  },
  'setting.workspace.worktrees': {
    directoryGroupId: 'settings-dev',
    order: 32,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 工作区与 Git',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Workspaces and Git',
    relatedIds: ['feature.git', 'feature.projects', 'setting.workspace.session', 'feature.code-review'],
  },
  'setting.application.general': {
    directoryGroupId: 'settings-app',
    order: 40,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 通用',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → General',
    relatedIds: [
      'setting.application.appearance',
      'setting.application.shortcuts',
      'feature.tasks-automation',
      'feature.remote-connect',
    ],
  },
  'setting.application.appearance': {
    directoryGroupId: 'settings-app',
    order: 41,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 外观',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → Appearance',
    relatedIds: ['setting.application.general', 'setting.application.development', 'feature.ai-assistant'],
  },
  'setting.application.input': {
    directoryGroupId: 'settings-app',
    order: 42,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 输入',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → Input',
    relatedIds: ['feature.voice-input', 'feature.ai-assistant', 'setting.application.shortcuts', 'setting.application.pet'],
  },
  'setting.application.shortcuts': {
    directoryGroupId: 'settings-app',
    order: 43,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 快捷键',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → Shortcuts',
    relatedIds: ['setting.application.input', 'setting.application.development', 'feature.terminal', 'feature.files-editor'],
  },
  'setting.application.pet': {
    directoryGroupId: 'settings-app',
    order: 44,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 偏好设置 → 桌面形象',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Preferences → Desktop avatar',
    relatedIds: ['feature.desktop-pet', 'feature.voice-input', 'setting.application.input'],
  },
  'setting.data.usage': {
    directoryGroupId: 'settings-data',
    order: 50,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 活动与用量',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Activity & usage',
    relatedIds: ['setting.ai.models', 'feature.insights', 'setting.data.diagnostics'],
  },
  'setting.data.archived': {
    directoryGroupId: 'settings-data',
    order: 51,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 已归档会话',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Archived sessions',
    relatedIds: ['feature.ai-assistant', 'feature.projects', 'setting.workspace.session'],
  },
  'setting.data.diagnostics': {
    directoryGroupId: 'settings-data',
    order: 52,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 诊断',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Diagnostics',
    relatedIds: ['setting.application.general', 'setting.data.usage', 'feature.terminal'],
  },
  'setting.data.storage': {
    directoryGroupId: 'settings-data',
    order: 53,
    shortcut: '⌘, / Ctrl+,',
    entryPathZh: '设置 (⌘, / Ctrl+,) → 设备 → 存储空间',
    entryPathEn: 'Settings (⌘, / Ctrl+,) → Device → Storage',
    relatedIds: ['setting.data.archived'],
  },
};

const CATEGORY_TO_FALLBACK_GROUP = {
  'feature:assistant': 'ai-collaboration',
  'feature:workspace': 'coding-workbench',
  'feature:connect': 'remote-devices',
  'feature:automation': 'skills-automation',
  'feature:application': 'creative-companion',
  'feature:data': 'skills-automation',
  'setting:assistant': 'settings-ai',
  'setting:workspace': 'settings-dev',
  'setting:automation': 'settings-tools',
  'setting:connect': 'settings-tools',
  'setting:application': 'settings-app',
  'setting:data': 'settings-data',
};

export function deriveFallbackEntryPath(capability, language = 'zh') {
  const destination = capability.destination ?? {};
  if (destination.kind === 'settings') {
    const page = destination.pageId ?? '';
    return language === 'zh'
      ? `设置 (⌘,) → 搜索“${capability.titleZh}”即可直达（${page}）`
      : `Settings (⌘,) → Search “${capability.titleEn}” to jump straight there (${page})`;
  }
  if (destination.kind === 'scene') {
    return language === 'zh'
      ? `左侧导航栏 → ${capability.titleZh}（也可按 ⌘K 搜索打开）`
      : `Left Sidebar → ${capability.titleEn} (or press ⌘K to open)`;
  }
  if (destination.kind === 'action') {
    return language === 'zh'
      ? `工作区导航栏或全局搜索 (⌘K) → 输入“${capability.titleZh}”打开`
      : `Workspace navigation or Global Search (⌘K) → Type “${capability.titleEn}”`;
  }
  return language === 'zh'
    ? `按 ⌘K 打开全局搜索，输入“${capability.titleZh}”即可定位`
    : `Press ⌘K for Global Search and type “${capability.titleEn}”`;
}

function compareDirectoryGroups(left, right) {
  const kindOrder = left.kind === right.kind ? 0 : left.kind === 'feature' ? -1 : 1;
  return kindOrder || left.order - right.order || left.id.localeCompare(right.id);
}

export function normalizePlaybookCatalog(rawCatalog) {
  const rawPlaybook = rawCatalog.playbook ?? {};
  const capabilityIdSet = new Set((rawCatalog.capabilities ?? []).map(({ id }) => id));

  const hero = {
    kickerZh: rawPlaybook.hero?.kickerZh || DEFAULT_HERO.kickerZh,
    kickerEn: rawPlaybook.hero?.kickerEn || DEFAULT_HERO.kickerEn,
    titleZh: rawPlaybook.hero?.titleZh || DEFAULT_HERO.titleZh,
    titleEn: rawPlaybook.hero?.titleEn || DEFAULT_HERO.titleEn,
    subtitleZh: rawPlaybook.hero?.subtitleZh || DEFAULT_HERO.subtitleZh,
    subtitleEn: rawPlaybook.hero?.subtitleEn || DEFAULT_HERO.subtitleEn,
    quickQueriesZh: Array.isArray(rawPlaybook.hero?.quickQueriesZh) && rawPlaybook.hero.quickQueriesZh.length
      ? rawPlaybook.hero.quickQueriesZh
      : DEFAULT_HERO.quickQueriesZh,
    quickQueriesEn: Array.isArray(rawPlaybook.hero?.quickQueriesEn) && rawPlaybook.hero.quickQueriesEn.length
      ? rawPlaybook.hero.quickQueriesEn
      : DEFAULT_HERO.quickQueriesEn,
  };

  const rawGroups = Array.isArray(rawPlaybook.directoryGroups) && rawPlaybook.directoryGroups.length
    ? rawPlaybook.directoryGroups
    : DEFAULT_DIRECTORY_GROUPS;

  const directoryGroups = [...rawGroups]
    .map((group, index) => ({
      ...group,
      order: Number.isFinite(group.order) ? group.order : (index + 1) * 10,
    }))
    .sort(compareDirectoryGroups);

  const groupIds = new Set(directoryGroups.map(({ id }) => id));
  const fallbackGroupsUsed = new Map();

  const capabilities = (rawCatalog.capabilities ?? []).map((capability, index) => {
    const defaults = DEFAULT_CAPABILITY_META[capability.id] ?? {};
    let directoryGroupId = capability.directoryGroupId || defaults.directoryGroupId;
    if (!directoryGroupId || !groupIds.has(directoryGroupId)) {
      const candidate = CATEGORY_TO_FALLBACK_GROUP[`${capability.kind}:${capability.categoryId}`];
      if (candidate && groupIds.has(candidate)) {
        directoryGroupId = candidate;
      } else {
        const sameKindGroup = directoryGroups.find((group) => group.kind === capability.kind);
        if (sameKindGroup) {
          directoryGroupId = sameKindGroup.id;
        } else {
          const syntheticId = `fallback-${capability.kind}-${capability.categoryId}`;
          if (!fallbackGroupsUsed.has(syntheticId)) {
            const cat = rawCatalog.categories?.[capability.categoryId];
            fallbackGroupsUsed.set(syntheticId, {
              id: syntheticId,
              kind: capability.kind,
              order: 900 + fallbackGroupsUsed.size,
              titleZh: cat?.titleZh ?? (capability.kind === 'feature' ? '更多功能' : '更多设置'),
              titleEn: cat?.titleEn ?? (capability.kind === 'feature' ? 'More features' : 'More settings'),
              descriptionZh: cat?.descriptionZh ?? '',
              descriptionEn: cat?.descriptionEn ?? '',
            });
          }
          directoryGroupId = syntheticId;
        }
      }
    }

    const order = Number.isFinite(capability.order)
      ? capability.order
      : Number.isFinite(defaults.order)
        ? defaults.order
        : 100 + index;

    const entryPathZh = capability.entryPathZh || defaults.entryPathZh || deriveFallbackEntryPath(capability, 'zh');
    const entryPathEn = capability.entryPathEn || defaults.entryPathEn || deriveFallbackEntryPath(capability, 'en');
    const shortcut = capability.shortcut || defaults.shortcut || '';

    const rawRelated = Array.isArray(capability.relatedIds) && capability.relatedIds.length
      ? capability.relatedIds
      : (defaults.relatedIds ?? []);
    const relatedIds = rawRelated.filter((id) => id !== capability.id && capabilityIdSet.has(id));

    return {
      ...capability,
      directoryGroupId,
      order,
      entryPathZh,
      entryPathEn,
      shortcut,
      highlightsZh: Array.isArray(capability.highlightsZh) ? capability.highlightsZh : [],
      highlightsEn: Array.isArray(capability.highlightsEn) ? capability.highlightsEn : [],
      scenariosZh: Array.isArray(capability.scenariosZh) ? capability.scenariosZh : [],
      scenariosEn: Array.isArray(capability.scenariosEn) ? capability.scenariosEn : [],
      tipsZh: Array.isArray(capability.tipsZh) ? capability.tipsZh : [],
      tipsEn: Array.isArray(capability.tipsEn) ? capability.tipsEn : [],
      relatedIds,
    };
  });

  const allGroups = [...directoryGroups, ...fallbackGroupsUsed.values()]
    .filter((group) => capabilities.some((capability) => capability.directoryGroupId === group.id))
    .sort(compareDirectoryGroups);

  const groupById = Object.fromEntries(allGroups.map((group) => [group.id, group]));

  const gettingStartedSource = Array.isArray(rawPlaybook.gettingStarted) && rawPlaybook.gettingStarted.length
    ? rawPlaybook.gettingStarted
    : DEFAULT_GETTING_STARTED;
  const gettingStarted = gettingStartedSource
    .filter((item) => capabilityIdSet.has(item.capabilityId))
    .map((item, index) => ({
      ...item,
      step: Number.isFinite(item.step) ? item.step : index + 1,
    }));

  const scenariosSource = Array.isArray(rawPlaybook.scenarios) && rawPlaybook.scenarios.length
    ? rawPlaybook.scenarios
    : DEFAULT_SCENARIOS;
  const scenarios = scenariosSource
    .map((scenario) => ({
      ...scenario,
      capabilityIds: (scenario.capabilityIds ?? []).filter((id) => capabilityIdSet.has(id)),
    }))
    .filter((scenario) => scenario.capabilityIds.length > 0);

  const orderedCapabilities = allGroups.flatMap((group) =>
    capabilities
      .filter((capability) => capability.directoryGroupId === group.id)
      .sort((left, right) => left.order - right.order || left.id.localeCompare(right.id)),
  );

  return {
    ...rawCatalog,
    capabilities: orderedCapabilities,
    playbook: {
      hero,
      gettingStarted,
      scenarios,
      directoryGroups: allGroups,
      groupById,
    },
  };
}

export function resolveRelatedCapabilities(catalog, capability, maxCount = 4) {
  const byId = new Map(catalog.capabilities.map((entry) => [entry.id, entry]));
  const chosen = [];
  const seen = new Set([capability.id]);

  for (const relatedId of capability.relatedIds ?? []) {
    const target = byId.get(relatedId);
    if (target && !seen.has(target.id)) {
      seen.add(target.id);
      chosen.push(target);
      if (chosen.length >= maxCount) return chosen;
    }
  }

  // Pair cross-kind entries in the same semantic category first (e.g. feature <-> setting),
  // then siblings in the same Functional Directory group.
  const crossKindSameCategory = catalog.capabilities.filter(
    (entry) => !seen.has(entry.id)
      && entry.categoryId === capability.categoryId
      && entry.kind !== capability.kind,
  );
  const sameGroup = catalog.capabilities.filter(
    (entry) => !seen.has(entry.id) && entry.directoryGroupId === capability.directoryGroupId,
  );

  for (const candidate of [...crossKindSameCategory, ...sameGroup]) {
    if (!seen.has(candidate.id)) {
      seen.add(candidate.id);
      chosen.push(candidate);
      if (chosen.length >= maxCount) break;
    }
  }

  return chosen;
}

export function resolveAdjacentCapabilities(catalog, capabilityId) {
  const list = catalog.capabilities;
  const index = list.findIndex(({ id }) => id === capabilityId);
  if (index < 0) return { previous: null, next: null };
  return {
    previous: index > 0 ? list[index - 1] : null,
    next: index < list.length - 1 ? list[index + 1] : null,
  };
}
