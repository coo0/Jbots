**中文** | [English](AGENTS.md)

# 远程桌面服务（`openbitfun-remote-desktop`）

所属分层：**服务实现层（Services）**（`src/crates/services/remote-desktop`）。

## 职责归属

- **被控端监管**（`host`，特性 `host`）。核验活动用户会话、`remote_control_allowed` 与「允许被远程桌面控制」（打开时检查，会话期间持续检查），唤醒已休眠的 macOS 显示器，通过 stdin/stdout JSON 运行外部 `openbitfun-rustdesk --host` sidecar（`host_process`：macOS/Linux 为子进程，Windows 由 LocalSystem 服务启动），经 OpenBitFun Link（`tunnel`、`ports`）按需暴露 RustDesk 服务端端口（桌面控制端）或托管 Web Viewer（移动端控制端），并在撤权或断开时回收全部资源。
- **控制端查看器**（`viewer`、`viewer_tunnel`，特性 `viewer`）。经 OpenBitFun Link 建立绑定目标设备的本地回环 `ViewerTunnel`，桌面端优先直接拉起原生 `openbitfun-rd` Flutter 桌面客户端独立 OS 窗口（`Contents/Helpers/openbitfun-rd.app/Contents/MacOS/openbitfun-rd`、`client/openbitfun-rd.app/Contents/MacOS/openbitfun-rd`、`client/openbitfun-rd.exe`、`client/openbitfun-rd`，`OPENBITFUN_RUSTDESK_SESSION=1`，通过进程环境变量透传主题、语言、本地化窗口标题及连接地址与一次性密码，并通过 stdin 管道与退出监控回收隧道和通知 OpenBitFun）；若本地未安装原生 Flutter 客户端，则回退到被控端托管 Web Viewer（回环令牌仅放在 URL 片段 `/#v2.<64-hex>` 中且禁止写入日志）。
- **Sidecar 发现**（`binaries`）。按顺序查找独立 AGPL-3.0 `openbitfun-rustdesk` 宿主程序与原生 RustDesk Flutter 桌面客户端（`OPENBITFUN_RUSTDESK_CLIENT_BIN` / `OPENBITFUN_RUSTDESK_BIN`、应用/CLI 打包资源、`~/.openbitfun/remote-desktop/rustdesk`、调试构建下的同级 fork 产物）。OpenBitFun 仓库内绝不引入或链接 AGPL 源码。
- **访问许可与锁屏**（`unlock`）。「允许被远程桌面控制」是桌面会话的唯一许可，仅查看的会话也不例外；默认关闭，只能在本机开启：macOS、Linux 输入系统密码，Windows 由管理员确认。不要为锁屏或管理员窗口另加开关。密码只核对一次，不保存、不写日志、不传输；旧版本保存密码的文件会被删除。被控端锁屏时不会代为解锁，由控制端在锁屏画面中输入密码。锁屏画面无法显示（Wayland）、屏幕正由其他账号使用（Windows）或会话仅查看时，必须明确拒绝。已有的标记文件名必须继续可读。
- **系统服务**（`system_service`，仅 Windows）。为管理员批准过的账号（`desktop-users`，一次 UAC 确认）以 LocalSystem 启动被控端。两个可执行文件都从受保护目录运行。被控端在调用者的会话中运行；该会话被 Windows 断开时，改在控制台的登录界面运行，会话变化时由服务更换被控端（`follow`）。不得显示其他账号的会话，也不得替用户接回已断开的会话：Windows 接回时不要求密码。macOS 和 Linux 不安装提权辅助程序。提权辅助服务不得启动由客户端指定的进程：请求中不含路径、参数或环境变量。文件、剪贴板和终端由已登录用户身份的伴随进程处理，不归 SYSTEM 被控端。Windows CLI 包在 `resources/openbitfun-rustdesk/` 中携带该服务（`stream_package_files`，与 `scripts/remote-desktop-package.mjs` 保持一致）。

## 边界约束

- 不得依赖 `assembly/core`、interface crate、应用层 crate 或 UI 源码。
- 所有非交互式子进程必须经 `openbitfun_services_core::process_manager::create_tokio_command` 启动。
- 禁止在本 crate 中直接引用或链接 AGPL RustDesk 代码；与 `openbitfun-rustdesk` 仅通过进程管道与本地回环 TCP 交互。

## 验证命令

```bash
cargo test -p openbitfun-remote-desktop --features host,viewer --lib
# 在其他系统上检查 Windows 代码（仅类型检查）：
cargo xwin clippy --target x86_64-pc-windows-msvc -p openbitfun-remote-desktop --features host,viewer --all-targets
```
