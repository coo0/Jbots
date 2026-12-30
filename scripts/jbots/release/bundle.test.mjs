import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { dryRun, verifyCatalog } from './update-catalog.mjs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checksums, hosts, installers, platformInfo } from './collect.mjs';
import { release } from './version.mjs';

// Structural fixtures only. Real APK certificate and DMG architecture checks run in native jobs.
const fixtures = String.raw`
import gzip, io, json, plistlib, struct, sys, tarfile, zipfile
from pathlib import Path
release = json.loads(sys.argv[1])
malformed = sys.argv[2]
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
def mac_tar(file, issue):
    cpu = 0x0100000c if 'macos-arm64' in file.name else 0x01000007
    def macho(kind):
        return struct.pack('<8I', 0xfeedfacf, cpu, 0, kind, 0, 0, 0, 0)
    prefix = 'JBots.app/Contents'
    with tarfile.open(file, 'w:gz') as t:
        def add(name, data=b'', kind=tarfile.REGTYPE, link='', mode=0o644):
            info = tarfile.TarInfo(name)
            info.type, info.linkname, info.mode, info.size = kind, link, mode, len(data)
            t.addfile(info, io.BytesIO(data))
        for path in ('JBots.app', prefix, prefix + '/MacOS', prefix + '/Frameworks',
                     prefix + '/Resources', prefix + '/Resources/nsh'):
            add(path, kind=tarfile.DIRTYPE, mode=0o755)
        version = release['desktop']
        add(prefix + '/Info.plist', plistlib.dumps(dict(
            CFBundleIdentifier='com.jbots.desktop', CFBundleExecutable='JBots', CFBundlePackageType='APPL',
            CFBundleVersion=version, CFBundleShortVersionString='0.0.0' if issue == 'version' else version)))
        add(prefix + '/MacOS/JBots', macho(2), mode=0o755)
        add(prefix + '/MacOS/jbots-desktop', kind=tarfile.SYMTYPE, link='../../outside' if issue == 'unsafe-link' else 'JBots')
        if issue == 'sidecar': add(prefix + '/MacOS/openbitfun-rustdesk', macho(2), mode=0o755)
        if issue == 'wrong-arch': cpu = 0x01000007
        add(prefix + '/Frameworks/libopenbitfun_desktop_lib.dylib', macho(6))
        add(prefix + '/Resources/nsh/app.json', b'{"id":"com.jbots.desktop"}')
        if issue != 'missing-ui': add(prefix + '/Resources/nsh/bundle.nshc', b'compiled bundle')
        if issue == 'traversal': add(prefix + '/Resources/../outside', b'bad')
        if issue == 'other-root': add('Extra.app', kind=tarfile.DIRTYPE)
        if issue == 'collision': add(prefix + '/MacOS/JBOTS', b'bad')
        if issue == 'hardlink': add(prefix + '/native', kind=tarfile.LNKTYPE, link=prefix + '/MacOS/JBots')
        if issue == 'file-as-dir': add(prefix + '/MacOS/JBots/nested', b'bad')
    if issue == 'truncated-gzip': file.write_bytes(file.read_bytes()[:-1])
    if issue == 'trailing-data': file.write_bytes(gzip.compress(gzip.decompress(file.read_bytes()) + b'bad'))
for file in map(Path, sys.argv[3:]):
    if file.name.endswith('.app.tar.gz'): mac_tar(file, malformed if 'macos-arm64' in file.name else '')
    if file.suffix == '.exe': file.write_bytes(pe(0x14c))
    if file.suffix == '.dmg': file.write_bytes(file.name.encode() + b'koly' + bytes(508))
    if file.suffix == '.AppImage': file.write_bytes(elf(62))
    if file.suffix == '.zip':
        with zipfile.ZipFile(file, 'w') as z:
            z.writestr('JBots/openbitfun-package.json', json.dumps(dict(bundleId='com.jbots.desktop', version=release['desktop'])))
            if malformed == 'service': z.writestr('JBots/OpenBitFun-RD-Service.exe', pe(0x8664))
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

async function fixture(t, malformed = '') {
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
    sources[p] = { run: p === 'android' ? 201 : 200, sha: (p === 'android' ? 'a' : 'b').repeat(40), id: i + 1, artifact,
      digest: `sha256:${String(i + 1).repeat(64)}` };
    mkdirSync(dir(p), { recursive: true });
  }
  const all = Object.entries(files).flatMap(([p, names]) => names.map(name => join(dir(p), name)));
  execFileSync('python3', ['-I', '-c', fixtures, JSON.stringify(release), malformed, ...all], { cwd, windowsHide: true });
  const sign = async p => writeFileSync(join(dir(p), hosts[p] ? 'SHA256SUMS' : `${files[p][0]}.sha256`), await checksums(dir(p), files[p]));
  for (const p of Object.keys(files)) await sign(p);
  const run = () => {
    writeFileSync(join(cwd, 'sources.json'), JSON.stringify(sources));
    return spawnSync(process.execPath, [fileURLToPath(new URL('./bundle.mjs', import.meta.url))], { cwd, encoding: 'utf8', windowsHide: true });
  };
  return { cwd, dir, file, run, sign, sources, files };
}

test('归集七个安装包与两个原生更新包，发行说明只列安装包', async t => {
  const { cwd, run, sources, files } = await fixture(t);
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  const out = join(cwd, 'jbots-release');
  const names = Object.values(files).flat();
  assert.deepEqual(readdirSync(out).sort(), [...names, 'SHA256SUMS'].sort());
  assert.equal(readFileSync(join(out, 'SHA256SUMS'), 'utf8'), await checksums(out, names));
  const record = JSON.parse(readFileSync(join(cwd, 'release-manifest.json')));
  assert.deepEqual(record.sources, sources);
  assert.equal(record.files.length, 9);
  const notes = readFileSync(join(cwd, 'release-notes.md'), 'utf8');
  assert.equal(installers.length, 7);
  for (const name of [...installers, '飞牛桌面', '35730', '调试证书', '未签名']) assert(notes.includes(name));
  for (const arch of ['arm64', 'x64']) {
    const [dmg, tar] = record.files.filter(file => file.platform === `macos-${arch}`)
      .sort((a, b) => Number(a.name.endsWith('.app.tar.gz')) - Number(b.name.endsWith('.app.tar.gz')));
    assert.equal(tar.name, dmg.name.replace(/\.dmg$/, '.app.tar.gz'));
    assert.equal(tar.signing, dmg.signing);
    assert(!notes.includes(tar.name));
  }
  assert.match(run().stderr, /already exists/);
});

for (const [issue, reason] of Object.entries({
  sidecar: /Unexpected remote desktop component/,
  service: /Unexpected remote desktop component/,
  version: /Wrong macOS bundle identity or version/,
  'wrong-arch': /Wrong macOS Mach-O type or architecture/,
  'missing-ui': /Incomplete macOS update bundle/,
  traversal: /Unsafe macOS archive path/,
  'other-root': /Unsafe macOS archive path/,
  collision: /Duplicate macOS archive path/,
  'unsafe-link': /Unsafe macOS archive entry/,
  hardlink: /Unsafe macOS archive entry/,
  'file-as-dir': /Invalid macOS archive directory layout/,
  'truncated-gzip': /EOFError/,
  'trailing-data': /Unexpected data after macOS tar terminator/,
})) {
  test(`已重算摘要的无效桌面包不能归集：${issue}`, async t => {
    const { cwd, run } = await fixture(t, issue);
    const result = run();
    assert.equal(result.status, 1);
    assert.match(result.stderr, reason);
    assert(!existsSync(join(cwd, 'jbots-release')));
  });
}

test('更新演练为七包和目录签名，拒绝乱序、错钥、篡改与无效策略', async t => {
  if (spawnSync('minisign', ['-v'], { windowsHide: true }).error?.code === 'ENOENT') return t.skip('requires minisign');
  const { cwd, run, file, sign } = await fixture(t);
  if (process.env.JBOTS_TEST_APK) {
    copyFileSync(process.env.JBOTS_TEST_APK, file('android'));
    await sign('android');
  }
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  const record = JSON.parse(readFileSync(join(cwd, 'release-manifest.json')));
  const { catalog, publicKey } = dryRun(cwd, record);
  const verify = () => verifyCatalog(cwd, record, catalog, publicKey);
  const data = verify();
  assert.equal(data.assets.length, 7);
  assert.equal(data.assets.find(a => a.platform === 'android').build, release.build);
  assert(data.assets.every(a => a.mode === 'manual' && a.signature));
  const interactive = [data.assets.find(a => a.kind === 'appimage').name];
  const preview = dryRun(cwd, record, { interactive });
  assert.throws(() => verifyCatalog(cwd, record, preview.catalog, preview.publicKey));
  const opted = verifyCatalog(cwd, record, preview.catalog, preview.publicKey, interactive);
  assert.deepEqual(opted.assets.filter(a => a.mode === 'interactive').map(a => a.name), interactive);
  assert.throws(() => dryRun(cwd, record, { interactive: [data.assets.find(a => a.kind === 'fpk').name] }), /Unsupported/);
  assert.throws(() => dryRun(cwd, record, { sequence: 0 }), /sequence/);
  assert.throws(() => dryRun(cwd, record, { rollout: 101 }), /rollout/);
  assert.throws(() => verifyCatalog(cwd, record, catalog, 'wrong'), /key/);
  const envelope = JSON.parse(catalog);
  envelope.payloadBase64 = Buffer.from('{}').toString('base64');
  assert.throws(() => verifyCatalog(cwd, record, JSON.stringify(envelope), publicKey), /verification/);
  record.files.reverse();
  assert.throws(verify);
  record.files.reverse();
  // Optional bridge to the standalone Rust consumer and the full APK verification pass.
  if (process.env.JBOTS_TEST_EXPORT) {
    const output = process.env.JBOTS_TEST_EXPORT;
    mkdirSync(output);
    for (const name of ['jbots-release', 'release-manifest.json', 'release-notes.md']) renameSync(join(cwd, name), join(output, name));
  } else {
    writeFileSync(join(cwd, 'jbots-release', record.files[0].name), 'corrupt');
    assert.throws(verify, /verification/);
  }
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
