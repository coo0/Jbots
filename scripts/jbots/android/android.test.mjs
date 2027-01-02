import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { addAndroidInstaller, androidEnvironment, androidManifest, androidPackageCommand, runnerEnvironment, verifyAndroidScope } from './android.mjs';
import { readServiceEnvironment } from '../services.mjs';
import { plan } from '../build.mjs';
import { release } from '../release/version.mjs';
import { mobilePackageCommand } from '../../package-mobile-nsh.mjs';

test('Android CI 按工作流限额验证，不混用本机配置或放过未限制的资源', () => {
  const yaml = readFileSync(new URL('../../../.github/workflows/jbots-android.yml', import.meta.url), 'utf8');
  assert.match(yaml, /CPUQuota=200% -p MemoryHigh=7G -p MemoryMax=8G -p MemorySwapMax=0/);
  const limits = { 'memory.high': '7516192768', 'memory.max': '8589934592', 'memory.swap.max': '0', 'cpu.max': '200000 100000' };
  const read = file => file === '/proc/self/cgroup' ? '0::/android.scope' : limits[file.split('/').pop()];
  verifyAndroidScope(true, read);
  assert.throws(() => verifyAndroidScope(false, read), /memory.high/);
  for (const key of Object.keys(limits)) {
    assert.throws(() => verifyAndroidScope(true, file => file.endsWith(key) ? 'max' : read(file)), /未生效/);
  }
});

test('Android 只投影独立安装身份，保留上游能力和默认入口', () => {
  const { desktop } = plan(['check']);
  const original = JSON.parse(readFileSync(new URL('../../../src/apps/mobile-nsh/nsh.json', import.meta.url)));
  assert.equal(original.id, 'com.openbitfun.mobile');
  const projected = androidManifest(desktop, undefined, false);
  assert.deepEqual(projected, { ...original, android: { permissions: ['VIBRATE'] }, name: 'JBots', id: 'com.jbots.mobile', icon: './icon.png', version: release.android, build: release.build });
  assert.throws(() => androidManifest(desktop, original));
  assert.throws(() => androidManifest(desktop, { ...projected, version: '../1' }));
  assert.match(mobilePackageCommand(['android']).args[1], /src[\\/]apps[\\/]mobile-nsh$/);
  assert.equal(mobilePackageCommand(['android'], {}, 'stage').args[1], 'stage');
  assert.throws(() => plan(['android', '--release']));
  if (process.platform === 'linux' && process.arch === 'x64') assert.deepEqual(plan(['android']).steps, [['scripts/jbots/android.mjs']]);
});

test('仅已配置目录的安卓自分发构建要求安装授权', () => {
  const { desktop } = plan(['check']);
  const hasPermission = value => value.android.permissions.includes('REQUEST_INSTALL_PACKAGES');
  assert.equal(hasPermission(androidManifest(desktop, undefined, true)), true);
  assert.equal(hasPermission(androidManifest(desktop, undefined, false)), false);
  assert.equal(hasPermission(androidManifest(desktop)), Boolean(readServiceEnvironment(
    fileURLToPath(new URL('../../../', import.meta.url))).JBOTS_CATALOG_URL));
});

const { JAVA_HOME: java, ANDROID_HOME: sdk } = process.env;
test('安装器仅追加独立 DEX，保留原始字节并拒绝错误 ABI 和摘要', {
  skip: !java || !sdk || !existsSync(join(sdk, 'platforms/android-35/android.jar')),
}, () => {
  const work = mkdtempSync(join(tmpdir(), 'jbots-installer-'));
  const run = (command, args) => execFileSync(command, args, { cwd: work, windowsHide: true });
  try {
    const base = join(work, 'base.zip');
    writeFileSync(join(work, 'classes.dex'), 'original');
    run(join(java, 'bin/jar'), ['cf', base, 'classes.dex']);
    rmSync(join(work, 'classes.dex'));
    const before = readFileSync(base);
    const result = addAndroidInstaller(base, work, sdk, java);
    assert.deepEqual(readFileSync(base), before);
    assert.equal(run('unzip', ['-p', result, 'classes.dex']).toString(), 'original');
    assert.ok(run('unzip', ['-p', result, 'classes2.dex']).includes('Lcom/jbots/mobile/UpdateInstaller;'));
    run(join(java, 'bin/javac'), ['-classpath', work, '-d', work,
      fileURLToPath(new URL('ApkChecksTest.java', import.meta.url))]);
    run(join(java, 'bin/java'), ['-ea', '-classpath', work, 'com.jbots.mobile.ApkChecksTest']);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('Android 构建不继承桌面缓存和高内存优化参数', () => {
  const base = { PATH: '/bin', CARGO_TARGET_DIR: 'desktop', CARGO_BUILD_JOBS: '8', CARGO_PROFILE_RUNNER_LTO: 'fat' };
  const env = androidEnvironment('/android', base);
  assert.equal(base.CARGO_TARGET_DIR, 'desktop');
  assert.notEqual(env.CARGO_TARGET_DIR, base.CARGO_TARGET_DIR);
  assert.equal(env.CARGO_BUILD_JOBS, '1');
  assert.equal(env.CARGO_PROFILE_RUNNER_LTO, 'off');
  assert.equal(env.CARGO_PROFILE_RUNNER_CODEGEN_UNITS, '64');
  assert.equal(env.CARGO_PROFILE_RUNNER_OPT_LEVEL, '1');
});


test('Android Actions 复用执行器工具链，不使用本地签名目录或桌面缓存', () => {
  const base = { PATH: '/bin', JAVA_HOME: '/jdk', ANDROID_HOME: '/sdk', RUNNER_TEMP: '/tmp/runner', CARGO_BUILD_JOBS: '8' };
  const env = runnerEnvironment(base);
  assert.equal(env.ANDROID_NDK_HOME, '/sdk/ndk/27.2.12479018');
  assert.equal(env.JAVA_HOME, '/jdk');
  assert.equal(env.CARGO_BUILD_JOBS, '1');
  assert.equal(env.CARGO_PROFILE_RUNNER_LTO, 'off');
  assert.equal(env.CARGO_TARGET_DIR, '/tmp/runner/target');
  assert.throws(() => runnerEnvironment({ ...base, ANDROID_HOME: '' }));
});

test('Android 本地和 CI 都将产品目录配置传给 NSH，不继承调用者的值', () => {
  const base = {
    PATH: '/bin', JAVA_HOME: '/jdk', ANDROID_HOME: '/sdk', RUNNER_TEMP: '/tmp/runner',
    JBOTS_CATALOG_URL: 'https://injected.invalid/preview.json', JBOTS_CATALOG_PUBKEY: 'injected',
  };
  const expected = readServiceEnvironment(fileURLToPath(new URL('../../../', import.meta.url)));
  for (const env of [androidEnvironment('/android', base), runnerEnvironment(base)]) {
    const command = androidPackageCommand('stage', env);
    assert.equal(command.command, 'nsh');
    assert.equal(command.env.CARGO_TARGET_DIR, env.CARGO_TARGET_DIR);
    for (const key of ['JBOTS_CATALOG_URL', 'JBOTS_CATALOG_PUBKEY']) {
      assert.equal(command.env[key], expected[key]);
      assert.notEqual(command.env[key], base[key]);
    }
  }
});
