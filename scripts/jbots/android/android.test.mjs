import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { androidEnvironment, androidManifest, runnerEnvironment } from './android.mjs';
import { plan } from '../build.mjs';
import { release } from '../release/version.mjs';
import { mobilePackageCommand } from '../../package-mobile-nsh.mjs';

test('Android 只投影独立安装身份，保留上游能力和默认入口', () => {
  const { desktop } = plan(['check']);
  const original = JSON.parse(readFileSync(new URL('../../../src/apps/mobile-nsh/nsh.json', import.meta.url)));
  assert.equal(original.id, 'com.openbitfun.mobile');
  const projected = androidManifest(desktop);
  assert.deepEqual(projected, { ...original, android: { permissions: ['VIBRATE'] }, name: 'JBots', id: 'com.jbots.mobile', icon: './icon.png', version: release.android, build: release.build });
  assert.throws(() => androidManifest(desktop, original));
  assert.throws(() => androidManifest(desktop, { ...projected, version: '../1' }));
  assert.match(mobilePackageCommand(['android']).args[1], /src[\\/]apps[\\/]mobile-nsh$/);
  assert.equal(mobilePackageCommand(['android'], {}, 'stage').args[1], 'stage');
  assert.throws(() => plan(['android', '--release']));
  if (process.platform === 'linux' && process.arch === 'x64') assert.deepEqual(plan(['android']).steps, [['scripts/jbots/android.mjs']]);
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
