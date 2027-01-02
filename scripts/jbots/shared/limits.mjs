import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const GiB = 1024 ** 3;
export const memory = { MemoryHigh: 15, MemoryMax: 16 };
export const cpuCount = 12;
const localScope = { memory, cpuCount };

export function verifyScope(read = readFileSync, { memory, cpuCount } = localScope) {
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
      CARGO_BUILD_JOBS: '8',
      CMAKE_BUILD_PARALLEL_LEVEL: '8',
      OPENBITFUN_PARALLEL_CARGO: '0',
      DPKG_DEB_THREADS_MAX: String(cpuCount),
      UV_THREADPOOL_SIZE: String(cpuCount),
      RAYON_NUM_THREADS: String(cpuCount),
    });
  }
  return env;
}

export function stepCommand(args, limited) {
  if (limited && ['scripts/jbots/package-linux.sh', 'scripts/jbots/desktop/linux/package-linux.sh'].includes(args[0])) {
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
