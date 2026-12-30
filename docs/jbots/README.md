# JBots 开发入口

[F05 · 用量查询、空间订阅与桌面双环](F05.md)｜[交互原型](F05-demo.html)｜[胶囊原型](F05-capsule.html)

[P0-08 自主更新：三端方案、离线协议与发行演练](P0-08.md)｜A–E 已本地实施，预览渠道默认关闭，待云端及实机验收。

JBots 基于 OpenBitFun 2.0 Preview 独立发行。根目录说明主要面向上游，开发 JBots 请从 `develop` 开始，使用独立构建入口。

| 目标 | 阅读顺序 |
|---|---|
| 接手某一端 | [总交接](HANDOVER.md) → [桌面](desktop/HANDOVER.md) / [安卓](android/HANDOVER.md) / [飞牛](fnos/HANDOVER.md) |
| 目录与上游差异 | [治理方案](P0-06H.md) → [共享边界](shared/INVENTORY.md) → [逐文件清单](shared/BASELINE.md) |
| 打包与统一下载 | [P0-06I 三端发行](P0-06I.md) · [版本配置](../../products/jbots/release.jsonc) |
| 新服务器接手 | [交接](HANDOVER.md) → [Linux 搭建](SERVER-SETUP.md) → [开发与测试](DEVELOPMENT.md) |
| 了解产品 | [技术架构](ARCHITECTURE.md) · [开发路线](ROADMAP.md) |
| 改品牌、服务、更新 | [独立化方案及八项审查](P0-03.md) · [产品配置](../../products/jbots/) |
| 引入上游功能 | [分支、同步与回退](UPSTREAM-SYNC.md) |
| AI 协作 | [仓库规则](../../AGENTS-CN.md)及目标目录最近的 AGENTS.md |

架构和路线整理自原工作区的 `JBots-architecture.md` 与 `JBots-phase1.md`。历史实验解释设计取舍，不是待执行指令。除克隆外，命令默认在仓库根目录执行。
