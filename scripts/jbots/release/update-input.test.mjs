import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { checksums, hosts, manifest, platformInfo } from './collect.mjs';
import { packages } from './draft.mjs';
import { recheckPublicBytes, verifyInput, verifyPublicRelease } from './update-input.mjs';
import { release } from './version.mjs';
import { preflightPreview } from './preview-catalog.mjs';
import { dryRun } from './update-catalog.mjs';

const hash = data => createHash('sha256').update(data).digest('hex');

async function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'jbots-update-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, 'jbots-release');
  mkdirSync(dir);
  const record = { schemaVersion: 1, release, sources: {}, files: [] };
  const desktop = Object.keys(hosts);
  for (const [i, platform] of [...desktop, 'android', 'fnos'].entries()) {
    const artifact = platform === 'android' ? `JBots-Android-ARM64-signed-${release.build}-2` :
      platform === 'fnos' ? `jbots-fnos-${release.fnos}-x86_64` : `jbots-desktop-${release.desktop}-${platform}`;
    record.sources[platform] = { run: 123, sha: 'a'.repeat(40), artifact, id: i + 1, digest: `sha256:${hash(artifact)}` };
    const names = hosts[platform] ? platformInfo(platform).files : packages.filter(name => name.endsWith(platform === 'android' ? '.apk' : '.fpk'));
    for (const name of names) {
      writeFileSync(join(dir, name), name); // Metadata/hash fixtures, not installable packages.
      record.files.push({ name, platform, version: hosts[platform] ? release.desktop : release[platform],
        signing: platform === 'android' ? 'jbots-debug-v2-v3' : platform === 'fnos' ? 'unsigned' : 'not-certified',
        size: Buffer.byteLength(name), sha256: hash(name) });
    }
  }
  const sums = await checksums(dir, packages);
  writeFileSync(join(dir, manifest), sums);
  writeFileSync(join(root, 'release-notes.md'), '# Preview\n');
  const save = () => writeFileSync(join(root, 'release-manifest.json'), JSON.stringify(record));
  save();
  const tag = `jbots-v${release.version}`;
  const info = { id: 42, draft: false, prerelease: true, tag_name: tag,
    assets: [...record.files, { name: manifest, size: Buffer.byteLength(sums), sha256: hash(sums) }]
      .map(({ name, size, sha256 }) => ({ name, size, state: 'uploaded', digest: `sha256:${sha256}`,
        browser_download_url: `https://github.com/coo0/Jbots/releases/download/${tag}/${name}` })) };
  return { root, dir, record, save, info };
}

test('归档拒绝来源、版本、签名状态、文件清单和包字节不一致', async t => {
  const { root, dir, record, save } = await fixture(t);
  const reject = async (apply, restore, reason) => {
    apply();
    save();
    await assert.rejects(verifyInput(root), reason);
    restore();
  };
  const originalDigest = record.sources.android.digest;
  await reject(() => { record.sources.android.digest = 'wrong'; }, () => { record.sources.android.digest = originalDigest; }, /Invalid or duplicate source/);
  await reject(() => { record.release = { ...release, build: release.build + 1 }; }, () => { record.release = release; }, /Release configuration mismatch/);
  const file = record.files[0];
  const { name, signing } = file;
  await reject(() => { file.signing = 'unsigned'; }, () => { file.signing = signing; }, /Package identity or signing mismatch/);
  const extra = join(dir, 'extra');
  await reject(() => writeFileSync(extra, ''), () => rmSync(extra), /Unexpected release files/);
  writeFileSync(join(dir, name), 'x');
  await assert.rejects(verifyInput(root), /size mismatch/);
  writeFileSync(join(dir, name), 'x'.repeat(file.size));
  await assert.rejects(verifyInput(root), /Package checksum mismatch/);
});

test('新发行输入和公开回读均要求两架构更新包且平台、摘要和大小正确', async t => {
  const { root, dir, record, save, info } = await fixture(t);
  assert.equal(record.files.length, 9);
  assert.deepEqual(await verifyInput(root, { inspect: false }), record);
  const native = record.files.filter(file => file.name.endsWith('.app.tar.gz'));
  assert.deepEqual(native.map(file => file.platform).sort(), ['macos-arm64', 'macos-x64']);
  const tar = native[0];
  const original = { ...tar };
  for (const [changes, reason] of [
    [{ platform: native[1].platform }, /Package identity or signing mismatch/],
    [{ signing: 'unsigned' }, /Package identity or signing mismatch/],
    [{ size: 512 * 1024 * 1024 + 1 }, /Package exceeds update limit/],
  ]) {
    Object.assign(tar, changes);
    save();
    await assert.rejects(verifyInput(root, { inspect: false }), reason);
    Object.assign(tar, original);
  }
  save();
  writeFileSync(join(dir, tar.name), 'x'.repeat(tar.size));
  await assert.rejects(verifyInput(root, { inspect: false }), /Package checksum mismatch/);
  const legacy = { ...record, files: record.files.filter(file => !native.includes(file)) };
  writeFileSync(join(root, 'release-manifest.json'), JSON.stringify(legacy));
  await assert.rejects(verifyInput(root, { inspect: false }), /Unexpected package count/);
  assert.throws(() => verifyPublicRelease({ ...info, assets: info.assets.filter(a => a.name !== tar.name) }, record, 42),
    /Unexpected public asset count/);
});

test('公开前校验把实际发行包、受信签名、发行参数和前序绑定在一起', async t => {
  const { root, record } = await fixture(t);
  const { catalog, desktop, publicKey } = dryRun(root, record, { sequence: 7 });
  const env = { PREVIEW_SEQUENCE: '7', PREVIEW_ROLLOUT: '100', PREVIEW_PAUSED: 'false' };
  const preflight = (preview = catalog, manifest = desktop, settings = env) =>
    preflightPreview(root, preview, settings, publicKey, catalog, manifest);
  const check = await preflight();
  await assert.rejects(check(async () => null), /sequence/);
  const tamper = value => JSON.stringify({ ...JSON.parse(value), signature: 'dGVzdA==' });
  await assert.rejects(preflight(tamper(catalog)), /Minisign signature/);
  await assert.rejects(preflight(catalog, tamper(desktop)), /Minisign signature/);
  await assert.rejects(preflightPreview(root, catalog, env, publicKey, catalog), /missing desktop manifest/);
  await assert.rejects(preflight(catalog, desktop, { ...env, PREVIEW_SEQUENCE: '8' }), /sequence mismatch/);
});

test('公开回读只允许 GitHub 附件地址，拒绝跨域跳转、截断及同长篡改', async t => {
  const { record, info } = await fixture(t);
  const sums = record.files.map(f => `${f.sha256}  ${f.name}\n`).sort((a, b) => a.slice(66) < b.slice(66) ? -1 : 1).join('');
  await recheckPublicBytes(info, record, 42, async url => {
    const name = url.split('/').pop();
    return url.startsWith('https://github.com/') ? Response.redirect(`https://release-assets.githubusercontent.com/github-production-release-asset/${name}`) : new Response(name === manifest ? sums : name);
  });
  await assert.rejects(recheckPublicBytes(info, record, 42, async () => Response.redirect('https://example.org/file')), /Unexpected asset/);
  for (const length of [0, info.assets[0].size, info.assets[0].size + 1]) {
    await assert.rejects(recheckPublicBytes(info, record, 42, async () => new Response('x'.repeat(length))), /Public bytes differ|Oversized/);
  }
});

test('公开预览须匹配指定 ID、标签及归档重建的十附件', async t => {
  const { record, info } = await fixture(t);
  assert.doesNotThrow(() => verifyPublicRelease(info, record, '42'));
  assert.throws(() => verifyPublicRelease(info, record, 43), /ID mismatch/);
  for (const mutate of [
    r => { r.draft = true; },
    r => { r.prerelease = false; },
    r => { r.tag_name = 'latest'; },
    r => { r.assets.pop(); },
    r => { r.assets[1] = r.assets[0]; },
    r => { r.assets[0].browser_download_url += '?mirror=true'; },
    r => { r.assets[0].digest = `sha256:${hash('other package')}`; },
    r => { r.assets.at(-1).digest = `sha256:${hash('other sums')}`; },
  ]) {
    const bad = structuredClone(info);
    mutate(bad);
    assert.throws(() => verifyPublicRelease(bad, record, 42), /public JBots preview|public asset/);
  }
});
