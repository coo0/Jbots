# OpenBitFun 命令行

安装 CLI，在终端里开始交互式会话，或从脚本发起一次任务并读取 JSON 结果。

## 安装发布版

在 [GitHub Releases](https://github.com/openBitFun/OpenBitFun/releases) 下载与操作系统和处理器匹配的 `OpenBitFun-CLI` 压缩包，完整解压。请将 `resources` 文件夹和 `openbitfun` 或 `openbitfun.exe` 保留在同一目录。

把可执行文件所在目录加入 `PATH`，打开一个新终端，检查安装情况。

```sh
openbitfun --help
openbitfun doctor
```

如果终端提示找不到命令，请检查 `PATH` 指向的目录里是否有可执行文件。也可以按照 [CLI 指南](https://github.com/openBitFun/OpenBitFun/blob/main/src/apps/cli/README.md)从源码安装。

## 在终端里对话

进入项目目录，运行 `openbitfun`。如果还没配置模型，在交互界面输入 `/connect` 添加模型，再用 `/models` 选择模型。试着让智能体解释一个文件，遇到权限请求时逐项确认。

输入 `/diff` 可以检查文件改动，输入 `/sessions` 可以继续之前的会话。

## 从脚本发起一次任务

配置好模型后，在命令行里试试一条无需访问项目文件的指令。

```sh
openbitfun exec "请给一篇介绍如何在 Linux 上运行测试的教程拟一个简短标题。" --output-format json
```

使用结果前，先检查退出码。JSON 模式会向标准输出写入一个结果对象，诊断信息则写入标准错误。默认情况下，`exec` 会拒绝需要审批的工具请求。需要逐步确认的任务可以在交互界面里完成。

## 打开浏览器界面

运行 `openbitfun web`，在浏览器中打开终端打印的地址。如果服务在前台运行，请保持该终端开启。更多命令见 [CLI 与终端交互指南](https://playbook.openbitfun.com/capabilities/feature.cli-tui/)。
