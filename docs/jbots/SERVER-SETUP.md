# Linux 开发服务器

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
