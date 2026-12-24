# 上游同步与回退

演练前查[共享风险与同步检查点](shared/INVENTORY.md)、[H1 固定差异清单](shared/BASELINE.md)。快照不代表上游最新状态；按实际选定提交重算，并检查各端交接所列工作树差异。

`origin` 是 coo0/Jbots。`develop` 日常开发，`main` 保留给正式发行，`upstream-base` 记录初始上游，`feature/bot` 保存早期功能，`snapshot/jbots-p0-01` 和标签 `jbots-p0-01` 用于恢复。源码同步不等于向客户端发布更新。

## 新克隆仅配置一次

先用 `git --no-pager remote` 查看名称。已有 upstream 时先核对归属，不重复 add，不覆盖未知远端。以下仅在新克隆执行：

```bash
git remote add upstream https://github.com/openBitFun/OpenBitFun.git
git remote set-url --push upstream disabled://upstream
git config --local remote.pushDefault origin
git --no-pager fetch origin
git --no-pager fetch --no-tags upstream release/2.0.0-preview:refs/remotes/upstream/release/2.0.0-preview
git --no-pager merge-base origin/develop upstream/release/2.0.0-preview
git --no-pager log --oneline -10 origin/develop..upstream/release/2.0.0-preview
```

若没有共同祖先、远端改写历史或分支消失，停止并确认，不改用 main 代替。

## P0-09 演练（非初始化步骤）

确认目标提交后再操作。以下使用 Bash，分支和目录名需未占用。记录合并前的 develop SHA 和选中的上游 SHA。

```bash
git --no-pager rev-parse origin/develop
read -r -p '已审查的上游提交 SHA: ' rev
git --no-pager merge-base --is-ancestor "$rev" upstream/release/2.0.0-preview &&
git worktree add -b sync/preview-review ../jbots-sync origin/develop &&
cd ../jbots-sync && git --no-pager merge --no-commit --no-ff "$rev"
```

在新工作树安装依赖，审查冲突与暂存差异，特别是产品投影、账号与更新开关、存储、原生桥、AGENTS 和许可证。不得整文件盲选一侧。交替构建上游和 JBots，验证默认行为、双开隔离及[回归项](DEVELOPMENT.md)，记录平台差异。得到授权后才提交同步分支并评审进入 develop，不移动历史快照。

合并进行中要放弃时，仅在演练目录确认状态后运行 `git merge --abort`。未合入的实验提交保留在隔离分支。已共享的合并用单独的 revert 变更，先核实父提交顺序和回归结果，不强推。只读恢复原型可用 `git worktree add --detach ../jbots-restore jbots-p0-01`。
