import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const script = fileURLToPath(import.meta.url);
const GiB = 1024 ** 3;
const memory = { MemoryHigh: 7, MemoryMax: 8 };
const cpuCount = 2;

export function verifyScope(read = readFileSync) {
  const group = /^0::(\/.*\.scope)$/m.exec(read('/proc/self/cgroup', 'utf8'))?.[1];
  if (!group) throw new Error('构建进程不在 cgroup v2 scope 中');
  const readLimit = name => read(join('/sys/fs/cgroup', group, name), 'utf8').trim();
  for (const [name, expected] of Object.entries({
    'memory.high': memory.MemoryHigh * GiB,
    'memory.max': memory.MemoryMax * GiB,
    'memory.swap.max': 0,
  })) {
    const actual = readLimit(name);
    if (actual !== String(expected)) throw new Error(`${name} 限制未生效：预期 ${expected}，实际 ${actual}`);
  }
  const actual = readLimit('cpu.max');
  const [quota, period] = actual.split(/\s+/).map(Number);
  if (!(period > 0 && quota === cpuCount * period)) {
    throw new Error(`CPUQuota=${cpuCount * 100}% 未生效：cpu.max 为 ${actual}`);
  }
}

export function buildEnvironment(base, limited) {
  const env = { ...base };
  delete env.OPENBITFUN_PREBUILT_UI;
  if (limited) {
    // Do not inherit a jobserver slot count from a caller such as make.
    for (const key of ['CARGO_MAKEFLAGS', 'MAKEFLAGS', 'MFLAGS']) delete env[key];
    Object.assign(env, {
      CARGO_BUILD_JOBS: '1',
      CMAKE_BUILD_PARALLEL_LEVEL: '1',
      OPENBITFUN_PARALLEL_CARGO: '0',
      DPKG_DEB_THREADS_MAX: String(cpuCount),
      UV_THREADPOOL_SIZE: String(cpuCount),
      RAYON_NUM_THREADS: String(cpuCount),
    });
  }
  return env;
}

export function stepCommand(args, limited) {
  if (limited && args[0] === 'scripts/jbots/package-linux.sh') {
    // mksquashfs has no portable thread-count environment variable. Apply its
    // CLI option without changing the shared packaging script or the PATH.
    return ['bash', '-c', `mksquashfs() { command mksquashfs "$@" -processors ${cpuCount}; }
export -f mksquashfs
exec bash "$@"`, 'jbots-linux-package', ...args];
  }
  return [args[0].endsWith('.sh') ? 'bash' : process.execPath, ...args];
}

export function runSteps(steps, { cwd, limited = false } = {}) {
  const env = buildEnvironment(process.env, limited);
  for (const step of steps) {
    const [command, ...args] = stepCommand(step, limited);
    const result = spawnSync(command, args, { cwd, windowsHide: true, stdio: 'inherit', env });
    if (result.error) throw result.error;
    if (result.signal) throw new Error(`${step[0]} 被信号 ${result.signal} 终止`);
    if (result.status !== 0) {
      console.error(`${step[0]} 失败（退出码 ${result.status}）`);
      return result.status ?? 1;
    }
  }
  return 0;
}

export function scopeArgs(steps) {
  return ['--user', '--scope', '--expand-environment=no',
    `--property=MemoryHigh=${memory.MemoryHigh}G`, `--property=MemoryMax=${memory.MemoryMax}G`,
    '--property=MemorySwapMax=0', `--property=CPUQuota=${cpuCount * 100}%`,
    '--', process.execPath, script, JSON.stringify(steps)];
}

export function runLimitedBuild(steps, cwd) {
  const result = spawnSync('systemd-run', scopeArgs(steps), { cwd, windowsHide: true, stdio: 'inherit' });
  if (result.status === 0) return 0;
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
