// One-time 2.0.9 reissue. Refuse any other source, catalog or release.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync, writeFileSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { readPreviewPublicKey } from '../shared/services.mjs';
import { verified, readPreviewHead, anonymousGitApi, publishPreview, retiredPreview, validateTransition } from './preview-channel.mjs';
import { signPayload, verifiedNative } from './update-catalog.mjs';
import { signFile, verifyFile } from './update-signature.mjs';
import { takeSecret } from './preview-catalog.mjs';
import { checkRelease } from './renew-preview.mjs';
import { checkDownloads } from './update-input.mjs';

const action = process.argv[2];
const secret = takeSecret(action, process.env);
const token = process.env.GH_TOKEN;
delete process.env.GH_TOKEN;
const repo = 'coo0/Jbots';
assert(process.env.GITHUB_REPOSITORY === repo && process.env.GITHUB_REF === 'refs/heads/develop');
const key = readPreviewPublicKey(process.cwd());
const name = 'JBots-2.0.9-26-android-arm64-v8a-debug.apk';
const apk = `new/${name}`;
const bytes = readFileSync(apk);
const sha = data => createHash('sha256').update(data).digest('hex');
const sha256 = sha(bytes);
const { head, previous, previousDesktop: desktop } = await readPreviewHead(anonymousGitApi);
assert.equal(head.object.sha, 'd1bc48be20e3ad9576ee6eb13b6d94ebed80f607');
const old = verified(previous, key);
const native = verifiedNative(desktop, old, key);
const prior = old.assets.find(a => a.platform === 'android');
assert(old.tag === 'jbots-v2.0.9' && prior.build === 25 && prior.sha256 === '5a580b448d0dc614764d54b64f0a3aa8af658328a33126523fec39122d336d1e');
const next = (issuedAt, signature) => ({ ...old, issuedAt, expiresAt: issuedAt + 30 * 86400,
  sequence: Number(process.env.GITHUB_RUN_ID), assets: old.assets.map(a => a !== prior ? a :
    { ...prior, name, size: bytes.length, build: 26, sha256, signature }) });
const transition = { desktop, previousDesktop: desktop };
const tagPath = `releases/tags/${old.tag}`;
async function api(path, method = 'GET', data, upload = false) {
  const headers = { 'Content-Type': upload ? 'application/octet-stream' : 'application/json' };
  if (token) headers.Authorization = `Bearer ${token}`;
  const response = await fetch(`https://${upload ? 'uploads' : 'api'}.github.com/repos/${repo}/${path}`, {
    method, headers, body: upload ? data : JSON.stringify(data), redirect: 'error', signal: AbortSignal.timeout(120000) });
  assert(response.ok, `${method} ${path}: ${response.status}`);
  if (response.status !== 204) return response.json();
}
if (action === 'backup') {
  await checkRelease(old, fetch, native);
  const info = await api(tagPath);
  assert(!info.immutable && !info.draft && info.prerelease);
  writeFileSync('backup/release.json', JSON.stringify(info));
  writeFileSync('backup/preview.json', previous);
  writeFileSync('backup/desktop.json', desktop);
  for (const file of [prior.name, 'SHA256SUMS']) {
    const parts = [];
    await checkDownloads([info.assets.find(a => a.name === file)], fetch, (_, chunk) => parts.push(chunk));
    writeFileSync(`backup/${file}`, Buffer.concat(parts));
  }
  verifyFile(`backup/${prior.name}`, prior.signature, key);
} else if (action === 'sign') {
  const dir = mkdtempSync(`${tmpdir()}/jbots-26-`);
  try {
    const path = `${dir}/key`;
    writeFileSync(path, secret, { mode: 0o600, flag: 'wx' });
    const signed = signPayload(next(Math.floor(Date.now()/1000), signFile(apk, path, key)), dir, path, key);
    validateTransition(signed, key, previous, undefined, retiredPreview(), transition);
    writeFileSync('signed.json', signed, { flag: 'wx' });
  } finally { secret.fill(0); rmSync(dir, { recursive: true, force: true }); }
} else {
  assert(action === 'publish' && token);
  const signed = readFileSync('signed.json', 'utf8');
  const data = validateTransition(signed, key, previous, undefined, retiredPreview(), transition);
  const signature = data.assets.find(a => a.platform === 'android').signature;
  verifyFile(apk, signature, key);
  assert.deepEqual(data, next(data.issuedAt, signature));
  const info = await api(tagPath);
  const saved = JSON.parse(readFileSync('backup/release.json'));
  const identity = r => [r.id, r.tag_name, r.draft, r.prerelease, r.immutable, r.body, r.assets.map(a => [a.id, a.name, a.digest]).sort()];
  assert.deepEqual(identity(info), identity(saved));
  const previousApk = info.assets.find(a => a.name === prior.name);
  const previousSums = info.assets.find(a => a.name === 'SHA256SUMS');
  const sums = readFileSync('backup/SHA256SUMS', 'utf8');
  assert.equal(previousSums.digest, `sha256:${sha(sums)}`);
  assert.equal(previousApk.digest, `sha256:${prior.sha256}`);
  const updated = sums.replace(`${prior.sha256}  ${prior.name}`, `${sha256}  ${name}`);
  const body = info.body.replace(prior.name, name).replace('构建 25', '构建 26');
  assert(updated !== sums && body.includes(name) && body.includes('构建 26'));
  const asset = id => `releases/assets/${id}`;
  const release = `releases/${info.id}`;
  const upload = async (file, payload) => {
    const result = await api(`${release}/assets?name=${file}`, 'POST', payload, true);
    assert.equal(result.digest, `sha256:${sha(payload)}`);
    return result;
  };
  const rename = (a, name) => api(asset(a.id), 'PATCH', { name });
  const remove = a => api(asset(a.id), 'DELETE');
  const fresh = await upload(name, bytes);
  const manifest = await upload('SHA256SUMS.26', Buffer.from(updated));
  try {
    await checkDownloads([fresh, manifest]);
    await rename(previousSums, 'SHA256SUMS.25');
    await rename(manifest, 'SHA256SUMS');
    await api(release, 'PATCH', { body });
    const check = await api(tagPath);
    assert.equal(check.body, body);
    const sumsAsset = check.assets.find(a => a.name === 'SHA256SUMS');
    assert(sumsAsset.id === manifest.id && sumsAsset.digest === manifest.digest);
    for (let attempt = 0; ; attempt++) {
      try { await checkDownloads([sumsAsset]); break; } catch (error) {
        if (attempt >= 10) throw error;
        await new Promise(resolve => setTimeout(resolve, 30000));
      }
    }
    await publishPreview(signed, key, (path, method, value) => api(`git/${path}`, method, value), previous,
      retiredPreview(), { desktop, expectedDesktop: desktop });
  } catch (error) {
    const state = await readPreviewHead((path) => api(`git/${path}`));
    if (state.previous === previous) {
      await remove(manifest);
      await rename(previousSums, 'SHA256SUMS');
      await api(release, 'PATCH', { body: info.body });
      await remove(fresh);
    }
    throw error;
  }
  const state = await readPreviewHead(path => api(`git/${path}`));
  assert(state.previous === signed && state.previousDesktop === desktop);
  await remove(previousApk);
  await remove(previousSums);
  await checkRelease(data, fetch, native);
  console.log('Verified Android 26, unchanged desktop catalog and release.', sha256);
}
