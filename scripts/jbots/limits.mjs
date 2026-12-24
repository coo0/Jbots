import { spawnSync } from 'node:child_process';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { cpuCount, memory, verifyScope, runSteps } from './shared/limits.mjs';

export { buildEnvironment, stepCommand, verifyScope, runSteps } from './shared/limits.mjs';

const script = fileURLToPath(import.meta.url);

export function scopeArgs(steps, prefix = []) {
  return ['--user', '--scope', '--expand-environment=no',
    `--property=MemoryHigh=${memory.MemoryHigh}G`, `--property=MemoryMax=${memory.MemoryMax}G`,
    '--property=MemorySwapMax=0', `--property=CPUQuota=${cpuCount * 100}%`,
    '--', ...prefix, process.execPath, script, JSON.stringify(steps)];
}

export function runLimitedBuild(steps, cwd) {
  // Keep flock alive inside the scope for all steps, independent of the checkout.
  const lock = ['flock', '-n', '-E', '75', `/run/user/${process.getuid()}/jbots-build.lock`];
  const result = spawnSync('systemd-run', scopeArgs(steps, lock), { cwd, windowsHide: true, stdio: 'inherit' });
  if (result.status === 0) return 0;
  if (result.status === 75) {
    console.error('已有 JBots 受限构建正在运行，请等待结束后再试。');
    return 75;
  }
  const reason = result.error?.message ?? result.signal ?? `退出码 ${result.status}`;
  console.error(`JBots 受限构建失败（${reason}）；请查看上方错误，并确认 systemd-run --user、cgroup v2 CPU/内存控制器可用。不会回退到无限制构建。`);
  return result.status ?? 1;
}

if (process.argv[1] && resolve(process.argv[1]) === script) {
  try {
    verifyScope();
    process.exitCode = runSteps(JSON.parse(process.argv[2]), { limited: true });
  } catch (error) {
    console.error(`JBots 构建已停止：${error.message}`);
    process.exitCode = 1;
  }
}
