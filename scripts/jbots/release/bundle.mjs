import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { copyFileSync, lstatSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checksums, collect, hosts, installers, manifest, packages, platformInfo } from './collect.mjs';
import { release } from './version.mjs';

const desktop = Object.keys(hosts);
const platforms = [...desktop, 'android', 'fnos'];
const extra = {
  android: `JBots-${release.android}-${release.build}-android-arm64-v8a-debug.apk`,
  fnos: `JBots-Server-${release.fnos}-x86_64-debug.fpk`,
};
const input = 'jbots-artifacts';
const out = 'jbots-release';
const positive = n => Number.isSafeInteger(n) && n > 0;

// The resolver authenticates workflow/job, artifact digest and ancestry. Bind its
// selected records to exact local directories before opening any artifact path.
function readSources() {
  assert(lstatSync('sources.json').isFile() && lstatSync(input).isDirectory());
  const sources = JSON.parse(readFileSync('sources.json', 'utf8'));
  assert.deepEqual(Object.keys(sources).sort(), [...platforms].sort(), 'Unexpected source platforms');
  const ids = new Set();
  const commits = new Map();
  for (const platform of platforms) {
    const { run, sha, artifact, id } = sources[platform];
    assert(positive(run) && positive(id) && !ids.has(id) && typeof sha === 'string' && /^[0-9a-f]{40}$/.test(sha),
      `Invalid or duplicate source: ${platform}`);
    assert(!commits.has(run) || commits.get(run) === sha, `Conflicting commit for run ${run}`);
    commits.set(run, sha);
    ids.add(id);
    if (platform === 'android') assert.match(artifact, new RegExp(`^JBots-Android-ARM64-signed-${release.build}-[1-9]\\d*$`));
    else assert.equal(artifact, platform === 'fnos' ? `jbots-fnos-${release.fnos}-x86_64` : `jbots-desktop-${release.desktop}-${platform}`);
  }
  assert.deepEqual(readdirSync(input).sort(), platforms.map(p => sources[p].artifact).sort(), 'Unexpected artifact directories');
  return sources;
}

function notes(files) {
  const rows = files.map(({ platform, name, version }) => {
    const label = {
      'linux-x64': 'Linux x64 · AppImage', 'windows-x64': name.endsWith('.exe') ? 'Windows x64 · 安装版' : 'Windows x64 · 便携版',
      'macos-arm64': 'macOS · Apple 芯片（M 系列）', 'macos-x64': 'macOS · Intel',
      android: `Android ARM64 · 完整 APK（构建 ${release.build}）`, fnos: '飞牛 x86_64 · JBots Server',
    }[platform];
    return `| ${label} | ${version} | \`${name}\` |`;
  });
  return `## JBots ${release.version} · 预览版

${release.notes.trim()}

### 从本页 Assets 选择下载

| 平台 | 组件版本 | 文件 |
| --- | --- | --- |
${rows.join('\n')}

同时下载 \`SHA256SUMS\`，安装前核对对应文件的 SHA-256。桌面包不保证正式签名或公证；安卓使用现有 JBots 调试证书，飞牛为未签名测试包。

### 升级提示

- 桌面：退出旧版并备份配置，Windows 安装版与便携版二选一。Ubuntu 侧栏浏览器沿用专用 AppArmor 配置，不要关闭系统保护。
- 安卓：同包名、同证书且构建号不倒退时覆盖安装；签名冲突先备份，勿直接卸载。
- 飞牛：停服备份配置和数据，再保留数据升级。从飞牛桌面以管理员身份打开管理台，无独立管理端口；升级后如需查看旧绑定密码，按提示输入旧管理密码迁移。客户端连接 **35730**（中转，仅该端口可做 TCP 透传）。已有自定义端口保持原配置。
`;
}

export async function bundle() {
  const sources = readSources();
  const metadata = ['release-manifest.json', 'release-notes.md'];
  for (const file of [out, ...metadata]) assert(!lstatSync(file, { throwIfNoEntry: false }), `Release output already exists: ${file}`);
  const stage = mkdtempSync(`${out}.tmp-`);
  const dir = join(stage, out);
  const written = [];
  try {
    await collect(dir);
    for (const [platform, file] of Object.entries(extra)) {
      const artifact = join(input, sources[platform].artifact);
      assert(lstatSync(artifact).isDirectory(), `Invalid directory: ${artifact}`);
      const sidecar = `${file}.sha256`;
      assert.deepEqual(readdirSync(artifact).sort(), [file, sidecar], `Unexpected artifact contents: ${artifact}`);
      for (const entry of [file, sidecar]) assert(lstatSync(join(artifact, entry)).isFile(), `Not a regular file: ${entry}`);
      copyFileSync(join(artifact, file), join(dir, file));
      assert.equal(readFileSync(join(artifact, sidecar), 'utf8'), await checksums(dir, [file]), `Checksum mismatch: ${file}`);
    }
    // Check staged bytes, never execute an installer or extract to the working tree.
    execFileSync('python3', ['-I', fileURLToPath(new URL('./inspect-packages.py', import.meta.url)), release.desktop, release.fnos],
      { cwd: dir, windowsHide: true, stdio: ['ignore', 'inherit', 'inherit'] });
    const files = platforms.flatMap(platform => (extra[platform] ? [extra[platform]] : platformInfo(platform).files).map(name => ({
      platform, name, version: extra[platform] ? release[platform] : release.desktop,
      signing: platform === 'android' ? 'jbots-debug-v2-v3' : platform === 'fnos' ? 'unsigned' : 'not-certified',
      size: lstatSync(join(dir, name)).size,
    })));
    assert.deepEqual(files.map(file => file.name).sort(), [...packages].sort(), 'Unexpected release packages');
    const sums = await checksums(dir, packages);
    const hashes = new Map(sums.trimEnd().split('\n').map(line => [line.slice(66), line.slice(0, 64)]));
    assert.equal(hashes.size, packages.length);
    assert.equal(new Set(hashes.values()).size, packages.length, 'Duplicate package bytes');
    for (const file of files) file.sha256 = hashes.get(file.name);
    writeFileSync(join(dir, manifest), sums);
    const record = { schemaVersion: 1, release, sources, files };
    const data = [JSON.stringify(record, null, 2) + '\n', notes(files.filter(file => installers.includes(file.name)))];
    for (const [index, file] of metadata.entries()) {
      writeFileSync(file, data[index], { flag: 'wx' });
      written.push(file);
    }
    renameSync(dir, out);
  } catch (error) {
    for (const file of written) rmSync(file, { force: true });
    throw error;
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await bundle();
