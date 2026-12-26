// The only writable ref is an isolated, single-file preview branch.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyFile } from './update-signature.mjs';
import { readPreviewPublicKey } from '../shared/services.mjs';

const repo = 'coo0/Jbots';
const ref = 'heads/jbots-updates';
const path = 'v1/preview.json';
const raw = `https://raw.githubusercontent.com/${repo}/jbots-updates/${path}`;

export function verified(text, key) {
  assert(Buffer.byteLength(text) <= 65536);
  const envelope = JSON.parse(text);
  assert.equal(text, JSON.stringify(envelope));
  assert.deepEqual(Object.keys(envelope), ['keyId', 'payloadBase64', 'signature']);
  assert.equal(envelope.keyId, createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex'));
  const bytes = Buffer.from(envelope.payloadBase64, 'base64');
  assert(bytes.length <= 49152 && bytes.toString('base64') === envelope.payloadBase64);
  const dir = mkdtempSync(join(tmpdir(), 'jbots-channel-'));
  try {
    const file = join(dir, 'payload');
    writeFileSync(file, bytes, { flag: 'wx' });
    verifyFile(file, envelope.signature, key);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  const data = JSON.parse(bytes);
  assert(bytes.equals(Buffer.from(JSON.stringify(data))));
  assert(data.product === 'jbots' && data.schemaVersion === 1 && data.channel === 'preview');
  assert(Number.isSafeInteger(data.sequence) && data.sequence > 0 && data.assets.length === 7);
  return data;
}

function version(v) {
  assert(/^\d+\.\d+\.\d+$/.test(v));
  return v.split('.').map(BigInt);
}

function nondecreasing(current, prior) {
  const next = version(current), old = version(prior);
  const index = next.findIndex((part, i) => part !== old[i]);
  assert(index < 0 || next[index] > old[index], 'Version rollback');
}

export function retiredPreview() {
  return readFileSync(new URL('./preview-2.0.17.json', import.meta.url), 'utf8');
}

function comparePackages(next, old, retired = false) {
  for (const asset of next.assets) {
    const prior = old.assets.find(a => a.platform === asset.platform && a.kind === asset.kind);
    assert(prior && asset.build >= prior.build, 'Package rollback');
    // The retired FPK used release numbering; it is no longer installed via
    // this catalog. Keep same-revision digest checks even across that boundary.
    if (!retired || asset.platform !== 'fnos') nondecreasing(asset.version, prior.version);
    if (asset.build ? asset.build === prior.build : asset.version === prior.version) {
      assert.equal(asset.sha256, prior.sha256, 'Same package revision has different bytes');
    }
  }
}

export function validateTransition(text, key, previous, now = Math.floor(Date.now() / 1000), retired) {
  const next = verified(text, key);
  assert(next.issuedAt <= now && now < next.expiresAt && next.expiresAt - next.issuedAt <= 30 * 86400, 'Invalid catalog time');
  assert(next.assets.every(a => a.mode === 'manual'), 'Only manual preview packages are approved');
  const baseline = retired === undefined ? undefined : verified(retired, key);
  const unified = next.assets.every(asset => asset.version === next.version);
  if (baseline) {
    // The old release tag and FPK used independent numbering. Desktop and APK
    // still use the same revision identity and must not replace published bytes.
    assert(next.sequence > baseline.sequence, 'Preview sequence must increase past the retired catalog');
    comparePackages(next, baseline, unified);
  }
  if (previous != null && previous !== text) {
    // Expiration never erases the predecessor. Match the signed retired package
    // set exactly (including when renewed), not just its release version.
    const old = verified(previous, key);
    assert(next.sequence > old.sequence, 'Preview sequence must increase');
    const oldNumbering = unified && baseline && old.tag === baseline.tag &&
      JSON.stringify(old.assets) === JSON.stringify(baseline.assets);
    if (!oldNumbering) nondecreasing(next.version, old.version);
    comparePackages(next, old, oldNumbering);
  }
  return next;
}

export async function readPreviewHead(api) {
  const head = await api(`ref/${ref}`, 'GET', undefined, true);
  let previous;
  if (head) {
    assert.equal(head.ref, `refs/${ref}`);
    const parent = await api(`commits/${head.object.sha}`);
    const tree = await api(`trees/${parent.tree.sha}?recursive=1`);
    assert(!tree.truncated && tree.tree.length === 2 && tree.tree[0].path === 'v1' && tree.tree[0].type === 'tree', 'Unexpected preview branch contents');
    const entry = tree.tree[1];
    assert(entry.path === path && entry.mode === '100644' && entry.type === 'blob' && entry.size <= 65536);
    const blob = await api(`blobs/${entry.sha}`);
    assert.equal(blob.encoding, 'base64');
    previous = Buffer.from(blob.content, 'base64').toString('utf8');
  }
  return { head, previous };
}

export async function publishPreview(text, key, api, expected, retired) {
  const { head, previous } = await readPreviewHead(api);
  if (expected !== undefined) assert.equal(previous, expected, 'Preview changed during renewal');
  const next = validateTransition(text, key, previous, undefined, retired);
  if (previous === text) return;
  const tree = await api('trees', 'POST', { tree: [{ path, type: 'blob', mode: '100644', content: text }] });
  const commit = await api('commits', 'POST', { message: `更新 JBots 预览目录 #${next.sequence}`, tree: tree.sha, parents: head ? [head.object.sha] : [] });
  // No force: two concurrent writers from the same parent cannot overwrite each other.
  if (head) await api(`refs/${ref}`, 'PATCH', { sha: commit.sha, force: false });
  else await api('refs', 'POST', { ref: `refs/${ref}`, sha: commit.sha });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const token = process.env.GH_TOKEN;
  delete process.env.GH_TOKEN;
  const renewal = process.env.GITHUB_WORKFLOW === 'JBots Renew Preview';
  assert(token && process.env.GITHUB_REPOSITORY === repo && process.env.GITHUB_REF === 'refs/heads/develop');
  if (renewal) {
    assert.equal(process.env.GITHUB_EVENT_NAME, 'workflow_dispatch');
    assert(process.argv[3], 'Missing original preview');
  } else {
    assert(['workflow_dispatch', 'push'].includes(process.env.GITHUB_EVENT_NAME) &&
      ['JBots Build All', 'JBots Preview Catalog'].includes(process.env.GITHUB_WORKFLOW));
  }
  const key = readPreviewPublicKey(fileURLToPath(new URL('../../../', import.meta.url)));
  const text = readFileSync(process.argv[2], 'utf8');
  await publishPreview(text, key, async (resource, method = 'GET', body, optional = false) => {
    const response = await fetch(`https://api.github.com/repos/${repo}/git/${resource}`, {
      method, headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(body), redirect: 'error', signal: AbortSignal.timeout(30000),
    });
    if (optional && response.status === 404) return null;
    assert(response.ok, `Git reference operation failed: ${response.status}`);
    return response.json();
  }, renewal ? readFileSync(process.argv[3], 'utf8') : undefined, renewal ? undefined : retiredPreview());
  for (let attempt = 0; ; attempt++) {
    const response = await fetch(raw, { redirect: 'error', signal: AbortSignal.timeout(15000) });
    if (response.ok && await response.text() === text) break;
    assert(attempt < 11, 'Preview ref written but anonymous readback not confirmed; check CDN before retrying');
    await new Promise(resolve => setTimeout(resolve, 30000));
  }
}
