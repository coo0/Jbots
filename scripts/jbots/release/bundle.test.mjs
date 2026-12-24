import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checksums, hosts, platformInfo } from './collect.mjs';
import { release } from './version.mjs';

// Structural fixtures only. Real APK certificate and DMG architecture checks run in native jobs.
const fixtures = String.raw`
import io, json, sys, tarfile, zipfile
from pathlib import Path
release = json.loads(sys.argv[1])
def elf(machine):
    return b'\x7fELF\x02\x01\x01\0AI\x02' + bytes(7) + bytes([machine, 0])
def pe(machine):
    return b'MZ' + bytes(58) + b'\x40\0\0\0PE\0\0' + machine.to_bytes(2, 'little')
def tar(files):
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode='w:gz') as t:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    return buf.getvalue()
for file in map(Path, sys.argv[2:]):
    if file.suffix == '.exe': file.write_bytes(pe(0x14c))
    if file.suffix == '.dmg': file.write_bytes(file.name.encode() + b'koly' + bytes(508))
    if file.suffix == '.AppImage': file.write_bytes(elf(62))
    if file.suffix == '.zip':
        with zipfile.ZipFile(file, 'w') as z:
            z.writestr('JBots/openbitfun-package.json', json.dumps(dict(bundleId='com.jbots.desktop', version=release['desktop'])))
            z.writestr('JBots/jbots-desktop.exe', pe(0x8664))
            z.writestr('JBots/openbitfun_desktop_lib.dll', pe(0x8664))
    if file.suffix == '.apk':
        with zipfile.ZipFile(file, 'w') as z:
            z.writestr('lib/arm64-v8a/libnsh.so', elf(183))
            z.writestr('AndroidManifest.xml', 'structural fixture')
            z.writestr('classes.dex', 'structural fixture')
            size = (40).to_bytes(8, 'little')
            z.fp.write(size + bytes(16) + size + b'APK Sig Block 42')
            z.start_dir = z.fp.tell()
    if file.suffix == '.fpk':
        app = tar({'admin/index.html': b'html', 'bin/jbots-relay': elf(62), 'bin/jbots-link-node': elf(62)})
        manifest = 'appname = jbots-relay\nplatform = x86\nversion = ' + release['fnos']
        file.write_bytes(tar({'app.tgz': app, 'manifest': manifest.encode()}))
`;

async function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), 'jbots bundle '));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const files = Object.fromEntries(Object.keys(hosts).map(p => [p, platformInfo(p).files]));
  files.android = [`JBots-${release.android}-${release.build}-android-arm64-v8a-debug.apk`];
  files.fnos = [`JBots-Server-${release.fnos}-x86_64-debug.fpk`];
  const sources = {};
  const dir = p => join(cwd, 'jbots-artifacts', sources[p].artifact);
  const file = p => join(dir(p), files[p][0]);
  for (const [i, p] of Object.keys(files).entries()) {
    const artifact = p === 'android' ? `JBots-Android-ARM64-signed-${release.build}-2` :
      p === 'fnos' ? `jbots-fnos-${release.fnos}-x86_64` : `jbots-desktop-${release.desktop}-${p}`;
    sources[p] = { run: p === 'android' ? 201 : 200, sha: (p === 'android' ? 'a' : 'b').repeat(40), id: i + 1, artifact };
    mkdirSync(dir(p), { recursive: true });
  }
  const all = Object.entries(files).flatMap(([p, names]) => names.map(name => join(dir(p), name)));
  execFileSync('python3', ['-I', '-c', fixtures, JSON.stringify(release), ...all], { cwd, windowsHide: true });
  const sign = async p => writeFileSync(join(dir(p), hosts[p] ? 'SHA256SUMS' : `${files[p][0]}.sha256`), await checksums(dir(p), files[p]));
  for (const p of Object.keys(files)) await sign(p);
  const run = () => {
    writeFileSync(join(cwd, 'sources.json'), JSON.stringify(sources));
    return spawnSync(process.execPath, [fileURLToPath(new URL('./bundle.mjs', import.meta.url))], { cwd, encoding: 'utf8', windowsHide: true });
  };
  return { cwd, dir, file, run, sign, sources, files };
}

test('归集不同已验证来源的七包，草稿文件与归档元数据分离', async t => {
  const { cwd, run, sources, files } = await fixture(t);
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  const out = join(cwd, 'jbots-release');
  const names = Object.values(files).flat();
  assert.deepEqual(readdirSync(out).sort(), [...names, 'SHA256SUMS'].sort());
  assert.equal(readFileSync(join(out, 'SHA256SUMS'), 'utf8'), await checksums(out, names));
  const record = JSON.parse(readFileSync(join(cwd, 'release-manifest.json')));
  assert.deepEqual(record.sources, sources);
  assert.equal(record.files.length, 7);
  const notes = readFileSync(join(cwd, 'release-notes.md'), 'utf8');
  for (const name of [...names, '35731', '35730', '调试证书', '未签名']) assert(notes.includes(name));
  assert.match(run().stderr, /already exists/);
});

for (const [scenario, mutate, reason] of [
  ['过期构建号', ({ sources }) => { sources.android.artifact = 'JBots-Android-ARM64-signed-0-2'; }, /match/],
  ['重复来源', ({ sources }) => { sources.android.id = sources.fnos.id; }, /duplicate source/],
  ['同一运行提交冲突', ({ sources }) => { sources.fnos.sha = 'c'.repeat(40); }, /Conflicting commit/],
  ['缺包', ({ file }) => rmSync(file('fnos')), /Unexpected artifact contents/],
  ['多余文件', ({ dir }) => writeFileSync(join(dir('android'), 'candidate.apk'), 'test'), /Unexpected artifact contents/],
  ['无效摘要', ({ file }) => writeFileSync(`${file('fnos')}.sha256`, 'bad'), /Checksum mismatch/],
  ['已重算摘要但架构错误', async ({ file, sign }) => {
    const bytes = readFileSync(file('linux-x64'));
    bytes[18] = 183;
    writeFileSync(file('linux-x64'), bytes);
    await sign('linux-x64');
  }, /Wrong ELF architecture/],
  ['符号链接', ({ file }) => {
    rmSync(file('android'));
    symlinkSync(file('fnos'), file('android'));
  }, /Not a regular file/],
]) {
  test(`拒绝${scenario}且不输出草稿`, { skip: process.platform === 'win32' && scenario === '符号链接' }, async t => {
    const data = await fixture(t);
    await mutate(data);
    const result = data.run();
    assert.equal(result.status, 1);
    assert.match(result.stderr, reason);
    for (const file of ['jbots-release', 'release-manifest.json', 'release-notes.md']) assert(!existsSync(join(data.cwd, file)));
    assert(!readdirSync(data.cwd).some(name => name.includes('.tmp-')));
  });
}
