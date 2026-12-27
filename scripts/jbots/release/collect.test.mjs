import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { installers, packages as releasePackages, platformInfo } from './collect.mjs';
import { release } from './version.mjs';

const version = release.desktop;
const packages = {
  'linux-x64': [`JBots-${version}-x86_64.AppImage`],
  'windows-x64': [`JBots-Desktop-${version}-windows-x64.exe`, `JBots-Desktop-${version}-windows-x64-portable.zip`],
  'macos-arm64': [`JBots-Desktop-${version}-macos-arm64.dmg`, `JBots-Desktop-${version}-macos-arm64.app.tar.gz`],
  'macos-x64': [`JBots-Desktop-${version}-macos-x64.dmg`, `JBots-Desktop-${version}-macos-x64.app.tar.gz`],
};
const payload = file => `fixture: ${file}`;
const sums = files => [...files].sort().map(file =>
  `${createHash('sha256').update(payload(file)).digest('hex')}  ${file}\n`).join('');

function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), 'jbots collect '));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const input = join(cwd, 'jbots-artifacts');
  const dir = name => join(input, `jbots-desktop-${version}-${name}`);
  for (const [name, files] of Object.entries(packages)) {
    mkdirSync(dir(name), { recursive: true });
    for (const file of files) writeFileSync(join(dir(name), file), payload(file));
    writeFileSync(join(dir(name), 'SHA256SUMS'), sums(files));
  }
  const run = (ci = false, requestedVersion = ci ? version : undefined) => {
    const script = fileURLToPath(new URL(ci ? '../ci-desktop.mjs' : './collect.mjs', import.meta.url));
    return spawnSync(process.execPath, ci ? [script, 'collect'] : [script], {
      cwd, windowsHide: true, encoding: 'utf8', env: { ...process.env, JBOTS_VERSION: requestedVersion },
    });
  };
  return { cwd, input, dir, run, local: join(cwd, 'dist/jbots/release'), legacy: join(cwd, 'jbots-release') };
}

test('平台与发行包包含两个更新归档，安装包集合仍为原七包', () => {
  for (const [name, files] of Object.entries(packages)) assert.deepEqual(platformInfo(name).files, files);
  const mobileAndServer = [
    `JBots-${release.android}-${release.build}-android-arm64-v8a-debug.apk`,
    `JBots-Server-${release.fnos}-x86_64-debug.fpk`,
  ];
  assert.deepEqual(releasePackages, [...Object.values(packages).flat(), ...mobileAndServer]);
  assert.deepEqual(installers, [
    ...packages['linux-x64'], ...packages['windows-x64'],
    packages['macos-arm64'][0], packages['macos-x64'][0], ...mobileAndServer,
  ]);
});

test('本地与旧 CI 入口各自输出五个桌面安装包、两个更新归档和校验文件，不混入飞牛', t => {
  const { input, run, local, legacy } = fixture(t);
  mkdirSync(join(input, 'jbots-fnos-2.0.11-x86_64'));
  const files = Object.values(packages).flat();
  for (const [ci, out] of [[false, local], [true, legacy]]) {
    const result = run(ci);
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(readdirSync(out).sort(), [...files, 'SHA256SUMS'].sort());
    for (const file of files) assert.equal(readFileSync(join(out, file), 'utf8'), payload(file));
    assert.equal(readFileSync(join(out, 'SHA256SUMS'), 'utf8'), sums(files));
    assert.match(run(ci).stderr, /Release output already exists/);
    assert.equal(readFileSync(join(out, 'SHA256SUMS'), 'utf8'), sums(files));
  }
});

test('本地与旧 CI 均拒绝与源码不一致的版本', t => {
  const { run, local, legacy } = fixture(t);
  for (const ci of [false, true]) {
    const result = run(ci, 'old');
    assert.equal(result.status, 1);
    assert.match(result.stderr, /does not match/);
  }
  assert.ok(!existsSync(local) && !existsSync(legacy));
});

for (const [label, change, error] of [
  ['旧版本归档', ({ input }) => mkdirSync(join(input, 'jbots-desktop-old-linux-x64')), /Unexpected desktop artifact/],
  ['额外的旧包', ({ dir }) => writeFileSync(join(dir('macos-x64'), 'old.dmg'), 'old'), /Unexpected artifact contents/],
  ['缺失平台', ({ dir }) => rmSync(dir('macos-x64'), { recursive: true }), /ENOENT/],
  ['仅含 DMG 的旧归档', ({ dir }) => {
    const [dmg, updater] = packages['macos-x64'];
    const artifact = dir('macos-x64');
    rmSync(join(artifact, updater));
    writeFileSync(join(artifact, 'SHA256SUMS'), sums([dmg]));
  }, /Unexpected artifact contents/],
  ['篡改摘要', ({ dir }) => writeFileSync(join(dir('macos-x64'), 'SHA256SUMS'), 'bad'), /Checksum mismatch/],
  ['更新包内容变化', ({ dir }) => writeFileSync(join(dir('macos-x64'), packages['macos-x64'][1]), 'bad'), /Checksum mismatch/],
  ['空包', ({ dir }) => writeFileSync(join(dir('macos-x64'), packages['macos-x64'][0]), ''), /empty package/],
  ['符号链接', ({ dir }) => {
    const file = join(dir('macos-x64'), packages['macos-x64'][0]);
    rmSync(file);
    symlinkSync('SHA256SUMS', file);
  }, /Unexpected artifact contents/],
]) {
  test(`拒绝${label}且不遗留部分输出`, { skip: label === '符号链接' && process.platform === 'win32' }, t => {
    const data = fixture(t);
    change(data);
    const result = data.run();
    assert.equal(result.status, 1);
    assert.match(result.stderr, error);
    const parent = join(data.cwd, 'dist/jbots');
    if (existsSync(parent)) assert.deepEqual(readdirSync(parent), []);
  });
}
