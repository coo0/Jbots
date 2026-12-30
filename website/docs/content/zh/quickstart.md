# 桌面端快速上手

安装 OpenBitFun，连接模型，再用一个熟悉的项目试试怎样提问和核对结果。

## 安装桌面端

在[官方下载页](https://openbitfun.com/zh/download)按操作系统和处理器选择安装包。桌面端支持 macOS、Windows 和 Linux。如果发布页提供了同名的 `.sig` 文件，安装前可按[下载校验指南](https://github.com/openBitFun/OpenBitFun/blob/main/docs/verify-downloads.zh-CN.md)验证签名。

## 连接模型

1. 打开**设置 → 设备 → 模型**，添加供应商连接。
2. 在连接表单里填写供应商要求的凭据。请勿将 API Key 发到聊天窗口。
3. 选择模型，点击**测试**。测试通过后，将它设为**主模型**。

使用自定义网关时，填写基础地址（Base URL）并选好请求格式。如果遇到 404，对照网关文档核对表单里预览的完整请求地址。例如，网关可能只支持 `/v1/chat/completions`，却收到了发往 `/v1/responses` 的请求。其他格式见[模型与供应商指南](https://playbook.openbitfun.com/capabilities/setting.ai.models/)。

## 发起第一次会话

点击侧边栏的 **+** 打开项目文件夹，在项目名旁点击**新建会话**。在输入框下方选择**标准**模式，核对当前模型。

智能体默认使用**完全访问**，可以直接修改文件、执行命令。如果希望自己处理审批请求，可在输入框下方选择**询问**。这种模式仍允许常规的工作区编辑，具体规则见[权限与自动审批](/zh/reference/setting.ai.permissions/)。

找一个带测试的项目，试着这样问。

> 在这个项目里，怎样只跑一项测试？请指出哪份文件定义了测试命令，解释怎样指定测试用例，先不要修改文件。

## 核对结果

打开智能体引用的文件，对照项目说明核实命令。遇到权限请求时，先看清要执行的操作。想实际验证时，在下一条消息里指定要跑的测试，再查看输出。如果有文件改动，可以在[差异视图](https://playbook.openbitfun.com/capabilities/feature.files-editor/)中逐项检查。
