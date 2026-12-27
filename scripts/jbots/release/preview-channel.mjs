// The only writable ref is the isolated preview branch.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { assertPreviewModes, readManifestFile, verifiedNative, verifyPayload } from './update-catalog.mjs';
import { nativeArchives } from './native-manifest.mjs';
import { readPreviewPublicKey } from '../shared/services.mjs';

const repo = 'coo0/Jbots';
const ref = 'heads/jbots-updates';
const path = 'v1/preview.json';
const nativePath = 'v1/desktop.json';

export function verified(text, key) {
  const data = verifyPayload(text, key);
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

export function validateTransition(text, key, previous, now = Math.floor(Date.now() / 1000), retired,
  { desktop, previousDesktop } = {}) {
  const next = verified(text, key);
  assert(next.issuedAt <= now && now < next.expiresAt && next.expiresAt - next.issuedAt <= 30 * 86400, 'Invalid catalog time');
  assertPreviewModes(next.assets);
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
  const native = desktop === undefined ? undefined : verifiedNative(desktop, next, key);
  if (previousDesktop !== undefined) {
    assert(native, 'Cannot remove the published desktop manifest');
    const old = verifiedNative(previousDesktop, previous === text ? next : verified(previous, key), key);
    if (native.version === old.version) {
      const revisions = data => nativeArchives(data).map(({ name, sha256, size }) => ({ name, sha256, size }));
      assert.deepEqual(revisions(native), revisions(old), 'Same macOS archive revision has different bytes');
    }
  }
  return next;
}

export async function readPreviewHead(api) {
  const head = await api(`ref/${ref}`, 'GET', undefined, true);
  if (!head) return { head, previous: undefined, previousDesktop: undefined };
  assert.equal(head.ref, `refs/${ref}`);
  const parent = await api(`commits/${head.object.sha}`);
  const tree = await api(`trees/${parent.tree.sha}?recursive=1`);
  const entries = new Map(tree.tree.map(entry => [entry.path, entry]));
  assert(!tree.truncated && tree.tree.length === entries.size && entries.get('v1')?.type === 'tree' &&
    entries.has(path) && entries.size === (entries.has(nativePath) ? 3 : 2), 'Unexpected preview branch contents');
  const read = async name => {
    const entry = entries.get(name);
    if (!entry) return undefined;
    assert(entry.mode === '100644' && entry.type === 'blob' && Number.isSafeInteger(entry.size) && entry.size > 0 && entry.size <= 65536);
    const blob = await api(`blobs/${entry.sha}`);
    assert.equal(blob.encoding, 'base64');
    const bytes = Buffer.from(blob.content, 'base64');
    assert.equal(bytes.length, entry.size, 'Unexpected preview blob size');
    return bytes.toString('utf8');
  };
  return { head, previous: await read(path), previousDesktop: await read(nativePath) };
}

export async function publishPreview(text, key, api, expected, retired, { desktop, expectedDesktop } = {}) {
  const { head, previous, previousDesktop } = await readPreviewHead(api);
  if (expected !== undefined) {
    assert.equal(previous, expected, 'Preview changed during renewal');
    assert.equal(previousDesktop, expectedDesktop, 'Desktop manifest changed during renewal');
    assert.equal(desktop, expectedDesktop, 'Renewal must preserve the desktop manifest');
  }
  const next = validateTransition(text, key, previous, undefined, retired, { desktop, previousDesktop });
  if (previous === text && previousDesktop === desktop) return;
  const files = [[path, text]];
  if (desktop !== undefined) files.push([nativePath, desktop]);
  const tree = await api('trees', 'POST', { tree: files.map(([path, content]) => ({ path, type: 'blob', mode: '100644', content })) });
  const commit = await api('commits', 'POST', { message: `更新 JBots 预览目录 #${next.sequence}`, tree: tree.sha, parents: head ? [head.object.sha] : [] });
  // No force: two concurrent writers from the same parent cannot overwrite each other.
  if (head) await api(`refs/${ref}`, 'PATCH', { sha: commit.sha, force: false });
  else await api('refs', 'POST', { ref: `refs/${ref}`, sha: commit.sha });
}

export async function anonymousGitApi(resource, method = 'GET', _body, optional = false) {
  assert.equal(method, 'GET');
  const response = await fetch(`https://api.github.com/repos/${repo}/git/${resource}`, {
    redirect: 'error', signal: AbortSignal.timeout(30000),
  });
  if (optional && response.status === 404) return null;
  assert(response.ok, `Cannot read preview branch: ${response.status}`);
  return response.json();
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
  const text = readManifestFile(process.argv[2]);
  const expected = renewal ? readManifestFile(process.argv[3]) : undefined;
  const expectedDesktop = renewal ? readManifestFile(join(dirname(process.argv[3]), 'original-desktop.json'), true) : undefined;
  const desktop = renewal ? expectedDesktop : readManifestFile(join(dirname(process.argv[2]), 'desktop.json'), true);
  await publishPreview(text, key, async (resource, method = 'GET', body, optional = false) => {
    const response = await fetch(`https://api.github.com/repos/${repo}/git/${resource}`, {
      method, headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify(body), redirect: 'error', signal: AbortSignal.timeout(30000),
    });
    if (optional && response.status === 404) return null;
    assert(response.ok, `Git reference operation failed: ${response.status}`);
    return response.json();
  }, expected, renewal ? undefined : retiredPreview(), { desktop, expectedDesktop });
  const files = [[path, text]];
  if (desktop !== undefined) files.push([nativePath, desktop]);
  for (let attempt = 0; ; attempt++) {
    const readback = await Promise.all(files.map(async ([name, content]) => {
      const response = await fetch(`https://raw.githubusercontent.com/${repo}/jbots-updates/${name}`, {
        redirect: 'error', signal: AbortSignal.timeout(15000),
      });
      return response.ok && await response.text() === content;
    }));
    if (readback.every(Boolean)) break;
    assert(attempt < 11, 'Preview ref written but anonymous readback not confirmed; check CDN before retrying');
    await new Promise(resolve => setTimeout(resolve, 30000));
  }
}
