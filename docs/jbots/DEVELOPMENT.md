# 日常开发

先完成[服务器初始化](SERVER-SETUP.md)或参考[上游贡献说明](../../CONTRIBUTING_CN.md)。多机只用 Git 传递源码。检查 `git --no-pager status -sb`，仅在干净的 develop 上用 `git --no-pager pull --ff-only origin develop` 快进。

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

## 回归检查

```bash
node --test --test-concurrency=1 scripts/product-customization/*.test.mjs scripts/cli-product.test.mjs scripts/product-identity-audit.test.mjs scripts/jbots/build.test.mjs
JBOTS_SERVICES=1 cargo test --locked -p openbitfun-config-contracts --lib conversion::
JBOTS_SERVICES=1 cargo test --locked -p openbitfun-core --no-default-features --features agent-runtime,git,skill-market --lib builtin_market_policy_preserves_custom_sources
git --no-pager diff --check
```

Rust 命令只测指定策略，不代替产品构建。0 项不算通过。按改动追加所在目录要求的类型、国际化、服务或平台检查。更新[交接](HANDOVER.md)和[路线](ROADMAP.md)。只暂存确认过的路径，检查 `git --no-pager diff --cached --check`，不提交日志、凭据、安装包或缓存。
