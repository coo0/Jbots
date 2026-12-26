# Linux 开发服务器

## 飞牛 x86_64 原生 FPK（本地调试）

仅提供中转、账号与配置存储，不部署 AI 任务运行时。使用 Linux x86_64、官方 fnpack 1.3.4、ImageMagick、Rust 和 npm。运行 `node scripts/jbots/build.mjs check`，再用 `FNPACK=/绝对路径/fnpack node scripts/jbots/build.mjs fnos`。产物位于 `dist/jbots/fnos/`，未签名，仅限本地调试。模板使用 fnOS 1.2.1200 起的多端口向导变量，本次二进制要求 glibc 2.35 或以上，真机待验。

以下为 P0-09 开发版，尚未在飞牛真机验收。已发布的 2.0.17 仍从 `http://NAS地址:35731/admin/` 登录（仅可信内网，勿做穿透）。

- 新安装只填中转端口（默认 `35730`），不设置公网地址，不使用飞牛官方中转。管理台由飞牛管理员从桌面打开，不再监听独立 Web 端口。改端口请用应用中心配置，并同步调整客户端和穿透规则。
- 统一网关把 `/app/jbots-relay/` 转发至应用目录下的 `app.sock`。仅信任私有 Unix Socket 上的管理员身份，普通用户不可用。不要对外代理套接字、放宽权限或自行添加身份头。优先通过 HTTPS 登录飞牛。
- 升级前必须停服并备份旧套件和整个私有状态目录。首次查看旧版可恢复密码需要输入一次**旧 JBots Server 管理密码**，不是飞牛密码。可稍后迁移，也可直接改密。旧绑定认证不依赖迁移。请一并保护 `gateway.key`、`issuer.key`、旧 `admin.json`、数据库及中转证书；切勿单独替换密钥。首次写入新格式后，回退须配对恢复升级前完整备份，不能只换旧程序。
- 未填写备注时显示「账号 01」等稳定编号，修改备注可清空；旧账号创建时间未知，不以升级时间代替。绑定密码默认掩码；2.0.5 起在管理台新增或改密后可点「查看」，2.0.7 起管理员登录后点眼睛即可查看，无需再次输入管理员密码。明文最多显示 15 秒。早期仅保存摘要的密码无法反查。
- 从飞牛桌面打开管理台，点击「新增绑定密码」，可填写账号备注。输入并确认 **6～256 个字符**的密码，不可重复。每个密码对应一个独立账号，最多 32 个（含停用账号）。建议使用长随机短语，不复用管理员密码。
- 同密码设备归入同一账号。账号卡片上的「修改绑定密码」保留该账号 ID 和已授权设备，仅使该账号的旧密码和未兑换票据失效；移除设备需单独操作。
- 升级前停服备份完整状态，先更新中转到 2.0.5，再使用配套多账号桌面端。2.0.2 原绑定自动迁移，历史账号不合并；无绑定的旧账号可单独「设置绑定密码」，原入组密钥失效。旧桌面仅在恰有一个有效绑定时可首次加入，新桌面不支持向 2.0.2 首次绑定。
- JBots 桌面登录只填 `192.168.1.100:35730` 和绑定密码。无需填写协议、申请或导入中转证书。远程访问用自备穿透工具做 **原始 TCP 透传**，目标为 NAS 的 35730，外部端口可不同，桌面填例如 `nas.example.com:30001`。不能使用仅 HTTP 反代、TLS 卸载、追加 PROXY 头的隧道。只映射中转端口，不映射 Web 管理或内部节点。
- 2.0.5 的中转端口复用初次认证和加密的 `/account`、`/directory`、`/mesh/v1`、`/mesh/et/`。备份时停服并保留整个私有状态目录（含身份数据库、签发密钥和 `relay-tls/`），不要单独重置证书。首次认证全站每分钟最多 10 次，含失败和中断；触发限速请稍后再试。
- 「删除账号」移除该账号的授权与目录记录，不保证立即断开已建立的 Link 连接。2.0.8 起卸载默认保留数据，只有勾选“同时删除所有 JBots Server 数据”才清空本实例。保留数据后重装沿用原绑定和中转配置。升级前请先停服备份 `/var/apps/jbots-relay/var/state`（含密钥，需保护权限）。如升级仍出现旧版“未确认显式卸载”，请停止操作，保留原包和日志，不要用旧版卸载代替升级。模型服务商加密同步尚未实现。

## 旧版多组 API（非飞牛独立部署，历史开发验证；新版管理界面仅用于 NAS）

先按下文准备工具链。在仓库根目录执行 `node scripts/jbots/build.mjs check`，再用受限单任务环境构建 `cargo build --locked -j 1 -p openbitfun-relay-server --bin jbots-relay`。管理台独立构建：`(cd src/apps/relay-server/jbots-admin && npm ci --ignore-scripts && npm run build)`。

- `JBOTS_STATE_DIR` 指向已创建的私有目录（0700），与静态目录互不包含。首次执行 `target/debug/jbots-relay init-admin operator`，在终端两次输入 6～256 个字符的管理员密码。仅首次创建 `admin.json`，不要把密码放进命令行。
- `JBOTS_PUBLIC_ORIGIN` 为不带路径和尾斜杠的规范 HTTPS 源；`MESH_ISSUER_KEY_FILE` 指向仅属主可读写的独立签发密钥文件（32 字节随机值的 64 位十六进制表示），不可复用账号接入密钥。`MESH_ISSUER_PEERS` 为逗号分隔的自建节点地址。
- 显式设置 `JBOTS_ADMIN_DIST` 为 `src/apps/relay-server/jbots-admin/dist` 的绝对路径后执行 `target/debug/jbots-relay serve`。默认仅监听 `127.0.0.1:35730`；不设管理台目录时管理接口和页面均关闭。
- 由可信 TLS 反向代理保留 `/admin/`、`/account/`、`/directory/`、`/mesh/v1/` 前缀及原始 Origin，限制后台访问范围。管理员使用 `/admin/` 创建账号并单次查看密钥；客户端只使用账号密钥。管理 Cookie 要求 HTTPS。此服务不替代 Link 流量节点。

## 开发机环境

以 Ubuntu 24.04 x86_64、普通用户、Bash 为例，按[桌面 CI](../../.github/workflows/desktop-package.yml)整理，尚未在目标机实跑。开发机不是生产中转站，无需开放公网端口。先检查 `uname -m`、`cat /etc/os-release`、`df -h .`、`free -h`。其他发行版需换算包名。

## 1. 系统依赖

```bash
sudo apt-get update
sudo apt-get install -y git openssh-client ca-certificates curl unzip build-essential cmake python3 pkg-config libssl-dev clang llvm lld
```

编译桌面端再安装：

```bash
sudo apt-get install -y libglib2.0-dev libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libsoup-3.0-dev librsvg2-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libasound2-dev libxdo-dev libleptonica-dev libtesseract-dev tesseract-ocr tesseract-ocr-eng
pkg-config --modversion gtk4 libadwaita-1 webkitgtk-6.0
```

## 2. 工具链

已有符合要求的工具可跳过。推荐 [Node.js](https://nodejs.org/en/download) 24 LTS（最低 22.12）、pnpm 12.26.0、[Rust](https://rustup.rs/) stable ≥1.97、[Bun](https://bun.sh/docs/installation) 1.3.14（对齐桌面 CI）。按链接安装或使用已有版本管理器。下例假设已有 nvm、rustup 和 Bun。

```bash
nvm install 24
nvm use 24
rustup toolchain install stable
export PATH="$HOME/.cargo/bin:$HOME/.bun/bin:$HOME/.nsh/bin:$PATH"
node --version && rustc --version && cargo --version && bun --version
```

若 Rust 仍旧，在项目终端使用 `export RUSTUP_TOOLCHAIN=stable` 后复查。新 SSH 会话需重新加载版本管理器和 PATH。

## 3. 克隆与初始化

使用服务器上已获仓库权限的 SSH 身份，首次连接按 GitHub 官方指纹核对主机。不要搬运 Mac 私钥、Git 内部目录、模型配置或缓存。从仓库父目录开始；已有副本先核对分支和工作区，不要覆盖。

```bash
git clone --branch develop git@github.com:coo0/Jbots.git
cd Jbots
git --no-pager status -sb
git --no-pager log -1 --oneline
corepack enable pnpm
pnpm --version
pnpm install --frozen-lockfile
pnpm exec nsh --version
pnpm run plugin-host:prepare
pnpm run check:build-prereqs
node scripts/jbots/build.mjs check
```

Corepack 应按 [package.json](../../package.json) 选择 pnpm。没有 Corepack 时，在用户管理的 Node 环境用 `npm install -g pnpm@12.26.0` 替代 enable 步骤。NSH 由安装脚本准备（当前 v0.10.0）；缺失用 `pnpm run nsh:install`。新机还需[配置只读 upstream](UPSTREAM-SYNC.md)。提交前确认 Git 作者身份。

## 4. 判断是否就绪

检查输出应为 `jbots`、`com.jbots.desktop`，再跑[开发指南](DEVELOPMENT.md)的聚焦测试。首次 Rust 构建需要下载依赖，不要直接加 `--offline`；内存不足可先 `export CARGO_BUILD_JOBS=2`。下载失败检查服务器 DNS、代理与证书，不照搬 Mac 的 localhost 代理。锁文件不匹配先核对版本和分支，勿删除锁文件。

无图形会话可检查配置、跑非 GUI 测试和编译。Linux 桌面交互需图形会话；macOS 打包、签名和启动验收回 Mac 做，Windows 安装测试回 Windows 做。
