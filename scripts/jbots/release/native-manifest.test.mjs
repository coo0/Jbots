import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { packages, platformInfo, hosts } from './collect.mjs';
import { nativeArchives, releaseUrl } from './native-manifest.mjs';
import { signPreview, verifyPreview } from './preview-catalog.mjs';
import { publishPreview, validateTransition } from './preview-channel.mjs';
import { checkRelease, renew } from './renew-preview.mjs';
import { signPayload, verifiedNative, verifyNativeManifest } from './update-catalog.mjs';
import { release } from './version.mjs';

const hash = body => createHash('sha256').update(body).digest('hex');

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'jbots-native-test-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const keyPath = join(root, 'key');
  const pub = join(root, 'pub');
  execFileSync('minisign', ['-G', '-W', '-s', keyPath, '-p', pub], { windowsHide: true, stdio: 'ignore' });
  const key = readFileSync(pub, 'utf8').trim().split(/\r?\n/).at(-1);
  const dir = join(root, 'jbots-release');
  mkdirSync(dir);
  const files = packages.map(name => {
    writeFileSync(join(dir, name), name);
    const platform = Object.keys(hosts).find(host => platformInfo(host).files.includes(name)) ??
      (name.endsWith('.apk') ? 'android' : 'fnos');
    const signing = { android: 'jbots-debug-v2-v3', fnos: 'unsigned' }[platform] ?? 'not-certified';
    return { name, platform, version: release.version, signing, size: Buffer.byteLength(name), sha256: hash(name) };
  });
  const record = { release, files };
  const settings = { sequence: 10, paused: false, rollout: 100 };
  const { catalog, desktop } = signPreview(root, record, settings, readFileSync(keyPath), key);
  const preview = verifyPreview(root, record, settings, catalog, key, { allowManual: false });
  const native = verifiedNative(desktop, preview, key);
  let count = 0;
  const sign = data => signPayload(data, root, keyPath, key, `payload-${++count}`);
  return { root, dir, record, key, catalog, desktop, preview, native, sign };
}

const hasMinisign = spawnSync('minisign', ['-v'], { windowsHide: true }).error?.code !== 'ENOENT';

test('原生清单签验九包而 v1 仍保留七包；拒绝错误版本、URL、包或签名', { skip: !hasMinisign }, t => {
  const { root, dir, record, key, catalog, desktop, preview, native, sign } = fixture(t);
  assert.equal(record.files.length, 9);
  assert.equal(preview.assets.length, 7);
  assert(preview.assets.every(a => !a.name.endsWith('.app.tar.gz')));
  assert.equal(JSON.parse(desktop).keyId, JSON.parse(catalog).keyId);
  verifyNativeManifest(root, record, desktop, preview, key);
  assert.throws(() => verifyNativeManifest(root, record, undefined, preview, key), /missing desktop manifest/);
  assert.throws(() => verifiedNative(sign({ ...native, version: '0.0.1' }), preview, key), /version differs/);
  const { platforms } = native;
  assert.deepEqual(Object.keys(platforms), ['darwin-aarch64-nsh', 'darwin-x86_64-nsh', 'linux-x86_64-nsh', 'windows-x86_64-nsh']);
  const win = platforms['windows-x86_64-nsh'];
  assert.match(win.url, /-portable\.zip$/);
  assert.match(win.setup.url, /\.exe$/);
  const { setup, ...portable } = win;
  for (const [asset, kind] of [[portable, 'zip'], [setup, 'exe'], [platforms['linux-x86_64-nsh'], 'appimage']]) {
    const signed = preview.assets.find(file => file.kind === kind);
    assert.deepEqual(asset, { url: releaseUrl(preview.tag, signed.name), signature: signed.signature, sha256: signed.sha256, size: signed.size });
  }
  const archive = nativeArchives(native)[0];
  assert.match(archive.name, /-macos-arm64\.app\.tar\.gz$/);
  const wrongUrl = structuredClone(native);
  wrongUrl.platforms['darwin-aarch64-nsh'].url = 'https://example.test/other.tar.gz';
  assert.throws(() => verifiedNative(sign(wrongUrl), preview, key), /Unexpected macOS archive URL/);
  const wrongDigest = structuredClone(native);
  wrongDigest.platforms['darwin-aarch64-nsh'].sha256 = 'f'.repeat(64);
  assert.throws(() => verifyNativeManifest(root, record, sign(wrongDigest), preview, key), /Desktop archive mismatch/);
  writeFileSync(join(dir, archive.name), 'tampered');
  assert.throws(() => verifyNativeManifest(root, record, desktop, preview, key), /verification/);
});

test('九包续签保持原生文件，双清单在同一次 ref 更新中发布并拒绝并发改变', { skip: !hasMinisign }, async t => {
  const { key, catalog, desktop, preview, native, sign, record } = fixture(t);
  const seconds = Math.floor(Date.now() / 1000);
  const original = sign({ ...preview, issuedAt: seconds - 30 * 86400, expiresAt: seconds });
  const renewed = sign(renew({ ...preview, issuedAt: seconds - 30 * 86400, expiresAt: seconds }, seconds));
  const changed = structuredClone(native);
  changed.platforms['darwin-aarch64-nsh'].sha256 = 'f'.repeat(64);
  assert.throws(() => validateTransition(renewed, key, catalog, seconds, undefined,
    { desktop: sign(changed), previousDesktop: desktop }), /Same macOS archive revision/);
  assert.throws(() => validateTransition(renewed, key, catalog, seconds, undefined,
    { previousDesktop: desktop }), /Cannot remove/);
  const writes = [];
  async function api(route, method = 'GET', body) {
    if (method !== 'GET') {
      writes.push([route, method, body]);
      return { sha: 'new' };
    }
    if (route === 'ref/heads/jbots-updates') return { ref: 'refs/heads/jbots-updates', object: { sha: 'old' } };
    if (route === 'commits/old') return { tree: { sha: 'root' } };
    if (route === 'trees/root?recursive=1') return { tree: [{ path: 'v1', type: 'tree' },
      ...[['preview', original], ['desktop', desktop]].map(([sha, content]) => ({ path: `v1/${sha}.json`,
        sha, type: 'blob', mode: '100644', size: Buffer.byteLength(content) }))] };
    return { encoding: 'base64', content: Buffer.from(route === 'blobs/desktop' ? desktop : original).toString('base64') };
  }
  await assert.rejects(publishPreview(renewed, key, api, original, undefined, { desktop }), /Desktop manifest changed/);
  assert.deepEqual(writes, []);
  await publishPreview(renewed, key, api, original, undefined, { desktop, expectedDesktop: desktop });
  assert.deepEqual(writes[0][2].tree.map(({ path, content }) => [path, content]), [['v1/preview.json', renewed], ['v1/desktop.json', desktop]]);
  assert.deepEqual(writes[1][2].parents, ['old']);
  assert.deepEqual(writes[2], ['refs/heads/jbots-updates', 'PATCH', { sha: 'new', force: false }]);

  const files = new Map(record.files.map(file => [file.name, file.name]));
  files.set('SHA256SUMS', record.files.map(a => `${a.sha256}  ${a.name}\n`).join(''));
  const assets = [...files].map(([name, body]) => ({ name, state: 'uploaded', size: Buffer.byteLength(body),
    digest: `sha256:${hash(body)}`, browser_download_url: releaseUrl(preview.tag, name) }));
  const request = async url => url.startsWith('https://api.github.com/') ?
    Response.json({ tag_name: preview.tag, draft: false, prerelease: true, assets }) :
    new Response(files.get(url.split('/').at(-1)));
  await checkRelease(preview, request, native);
  await assert.rejects(checkRelease(preview, request));
  files.set(nativeArchives(native)[0].name, 'tampered');
  await assert.rejects(checkRelease(preview, request, native), /Public bytes differ/);
});
