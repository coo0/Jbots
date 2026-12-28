# 日常开发

按[总交接](HANDOVER.md)分端维护；动手前用[共享清单](shared/INVENTORY.md)确认写入人、上游入口和已有改动。共享模块只允许一个窗口写入，其他窗口分别回归。提交、打包、实机验收和发布分开记录。[目录方案](P0-06H.md)不是当前命令或路径清单。

先完成[服务器初始化](SERVER-SETUP.md)或参考[上游贡献说明](../../CONTRIBUTING_CN.md)。多机只用 Git 传递源码。检查 `git --no-pager status -sb`，仅在干净的 develop 上用 `git --no-pager pull --ff-only origin develop` 快进。

## 完整复用 OpenBitFun

以用户能完成的整个操作为复用单位，不只移植核心命令。开发前沿上游调用链逐项核对业务入口（含菜单、侧栏和折叠布局）、组件与交互、状态和事件、持久化、失败提示、取消、重试及重启恢复。多个入口共用同一份状态和操作，优先使用原有实现；仅在 JBots 确有产品差异的地方通过窄接口适配，保留上游默认行为、兼容标识和权限边界。

验收按实际入口走通正常、异常和恢复路径，检查跨窗口同步及本机与远程的作用域。交接注明已复用部分、刻意保留的差异及理由，分别记录定向测试、构建和真机证据。核心命令成功不代表整条流程验收通过。

## 桌面界面

OpenBitFun 已有的功能优先复用原有组件、交互和实现，不为 JBots 另做一套。仅在产品行为确有差异时定制，沿用上游布局、图标、间距、主题令牌和紧凑布局规则；例如设备改名使用名称旁的铅笔按钮及原有弹窗。

## 飞牛管理台界面

账号操作统一复用 `src/apps/relay-server/jbots-admin/src/AdminDialog.vue`。表单、查看和危险确认使用相同宽度、圆角、间距及按钮排列，内容高度自适应。删除、移除使用明确的危险按钮和后果说明，不混用独立消息框。图标按钮应带可访问名称；旧账号不支持的操作要明确说明原因及下一步。

## GitHub 三端打包

以 [P0-06I](P0-06I.md) 为准。`node scripts/jbots/release/version.mjs` 检查组件配置；`JBots Build All` 统一构建，`JBots Unified Release` 仅归集与可选草稿。

`.github/workflows/jbots-desktop.yml` 使用 GitHub 托管的四种原生环境。工作流进入默认分支后，手动运行 `JBots Desktop Package` 只生成 Actions 附件；标签也只构建，不再写草稿。Windows x64 提供安装包和免安装 ZIP（仍使用用户配置目录），Linux x64 仅提供 AppImage（四个平台共五包），macOS 分 Apple Silicon 和 Intel 两份 DMG。检查 SHA256SUMS 和真机安装升级结果后再考虑发布；Windows 未签名、macOS 仅临时签名。

飞牛调试包通过 `bash scripts/jbots/test-fnos-lifecycle.sh <FPK路径>` 回归升级、默认保留和非法删除路径；该测试不操作真实 NAS。

## 配置与构建

[构建入口](../../scripts/jbots/build.mjs)复用上游产品投影。修改[产品身份](../../products/jbots/product.jsonc)、[服务](../../products/jbots/services.jsonc)、[外链](../../products/jbots/links.jsonc)或[更新](../../products/jbots/updates.jsonc)后重新构建。字段见 [P0-04C 实施记录](P0-03.md)。服务空值关闭，文件缺失或更新主源、公钥不成对会报错。用户模型 API 不是设备 Link 的 relay，不写入产品文件。

```bash
node scripts/jbots/build.mjs check
# 以下按需选一项，从 check 的 desktop.output 或 cli.output 定位产物
node scripts/jbots/build.mjs desktop --profile release-fast
node scripts/jbots/build.mjs desktop
node scripts/jbots/build.mjs cli
```

release-fast 用于本机验收；默认桌面构建不等于已公证或发布。macOS 需核实最终包，不能仅凭 Cargo 的 Finished 判断成功。启动前退出旧 JBots，使用本次输出中的 JBots.app，避免启动台打开旧版。不要覆盖旧包或清除用户数据。

## Linux 发行包（P0-05A）

在 Ubuntu 24.04 本机构建，除桌面开发环境外需 `jq`、`desktop-file-utils`、`dpkg-dev`、`squashfs-tools`、`curl` 与 WebKitGTK 6 运行库，确保 `nsh` 在 PATH。先执行上面的 `check`，然后按需选择：

```bash
node scripts/jbots/build.mjs appimage --profile release-fast
(cd dist/jbots && sha256sum -c SHA256SUMS)
```

默认配置为 `release`。每次均从产品入口构建，`dist/jbots/SHA256SUMS` 只列本次选中的格式及 tar.gz；同名文件被替换，其他历史文件不属于本次交付。AppImage 默认下载并验证对应架构的 Type 2 runtime；离线时可设置 `JBOTS_APPIMAGE_RUNTIME` 为本地 runtime 路径，仍强制校验。哈希变化时停止并审查来源，不跳过校验。

校验下载的 `SHA256SUMS` 后，以普通桌面用户执行（文件名按版本调整）：

```bash
chmod +x JBots-2.0.0-x86_64.AppImage
./JBots-2.0.0-x86_64.AppImage --install
```

安装和更新通过 `pkexec` 请求管理员确认，固定安装到 `/opt/JBots/JBots.AppImage`，注册图标和桌面入口。Ubuntu 限制用户命名空间时只为该路径加载 `/etc/apparmor.d/jbots-appimage`，不关闭系统限制或 WebKit 沙箱。不要用 sudo 运行主程序。受限环境下直接启动可选择继续便携运行，但内置浏览器可能不可用。检查主进程 `/proc/<PID>/attr/current` 应为 `jbots-appimage (unconfined)`，再实际打开网页。历史 `deb` 和 `linux` 命令仅保留本地兼容，旧六包草稿任务不再随推送触发。

### Linux 单实例回归

用本次 AppImage 运行以下命令（可另追加同批次旧 DEB 路径）（按版本调整文件名），需 `xvfb-run`、`xauth`、`dbus-run-session`、`gdbus` 和可用的 FUSE。测试在独立用户目录和桌面总线下执行，不安装 DEB；验证重复启动、进程归属及上游目录哨兵文件，不等同于窗口恢复或真实账号验收。

```bash
bash scripts/jbots/test-linux-instance.sh dist/jbots/JBots-2.0.0-x86_64.AppImage
```

## 回归检查

```bash
node --test --test-concurrency=1 scripts/product-customization/*.test.mjs scripts/cli-product.test.mjs scripts/product-identity-audit.test.mjs scripts/jbots/build.test.mjs
JBOTS_SERVICES=1 cargo test --locked -p openbitfun-config-contracts --lib conversion::
JBOTS_SERVICES=1 cargo test --locked -p openbitfun-core --no-default-features --features agent-runtime,git,skill-market --lib builtin_market_policy_preserves_custom_sources
git --no-pager diff --check
```

Rust 命令只测指定策略，不代替产品构建。0 项不算通过。按改动追加所在目录要求的类型、国际化、服务或平台检查。更新[交接](HANDOVER.md)和[路线](ROADMAP.md)。只暂存确认过的路径，检查 `git --no-pager diff --cached --check`，不提交日志、凭据、安装包或缓存。
