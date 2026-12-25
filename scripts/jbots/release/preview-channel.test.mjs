import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { publishPreview, validateTransition } from './preview-channel.mjs';
import { signFile } from './update-signature.mjs';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'jbots-ref-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const secret = join(root, 'secret'), pub = join(root, 'public'), file = join(root, 'payload');
  execFileSync('minisign', ['-G', '-W', '-s', secret, '-p', pub], { windowsHide: true, stdio: 'ignore' });
  const key = readFileSync(pub, 'utf8').trim().split('\n').at(-1);
  const keyId = createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex');
  const now = Math.floor(Date.now() / 1000);
  function sign(sequence, changes = {}) {
    const payload = { product: 'jbots', schemaVersion: 1, channel: 'preview', sequence, version: '2.0.1',
      issuedAt: now - 10, expiresAt: now + 600, paused: false,
      assets: Array.from({ length: 7 }, (_, i) => ({ platform: String(i), kind: 'zip', build: 0,
        mode: 'manual', version: '2.0.1', sha256: String(i) })), ...changes };
    const bytes = Buffer.from(JSON.stringify(payload));
    writeFileSync(file, bytes);
    return JSON.stringify({ keyId, payloadBase64: bytes.toString('base64'), signature: signFile(file, secret, key) });
  }
  return { sign, key };
}

test('signed preview transitions reject stale catalogs, changed bytes and rollback; allow pause and renewal', t => {
  const { sign, key } = fixture(t);
  const initial = sign(10), pause = sign(11, { paused: true });
  assert.equal(validateTransition(pause, key, initial).paused, true);
  assert.equal(validateTransition(sign(12, { version: '2.0.2' }), key, pause).paused, false);
  assert.throws(() => validateTransition(initial, key, pause), /sequence/);
  assert.throws(() => validateTransition(sign(12, { version: '1.9.9' }), key, pause), /rollback/);
  const old = validateTransition(initial, key);
  old.assets[0].sha256 = 'changed';
  assert.throws(() => validateTransition(sign(13, { assets: old.assets }), key, pause), /different bytes/);
  assert.throws(() => validateTransition(sign(13, { expiresAt: 1 }), key), /time/);
  assert.throws(() => validateTransition(sign(13, { channel: 'stable' }), key));
  assert.throws(() => validateTransition(initial.replace('payloadBase64', 'other'), key));
});

test('only a standalone single-file preview branch is writable, with non-force and idempotent updates', async t => {
  const { sign, key } = fixture(t);
  let current, pending;
  const calls = [];
  async function api(route, method = 'GET', body) {
    if (route === 'ref/heads/jbots-updates') return current ? { ref: 'refs/heads/jbots-updates', object: { sha: 'base' } } : null;
    if (route === 'commits/base') return { tree: { sha: 'root' } };
    if (route === 'trees/root?recursive=1') return { tree: [{ path: 'v1', type: 'tree' }, { path: 'v1/preview.json', type: 'blob', sha: 'old', mode: '100644', size: current.length }] };
    if (route === 'blobs/old') return { encoding: 'base64', content: Buffer.from(current).toString('base64') };
    calls.push([route, method]);
    if (route === 'trees') {
      assert.equal(body.tree.length, 1);
      assert.equal(body.tree[0].path, 'v1/preview.json');
      pending = body.tree[0].content;
    } else if (route === 'commits') assert.deepEqual(body.parents, current ? ['base'] : []);
    else {
      if (current) assert.deepEqual(body, { sha: 'next', force: false });
      else assert.equal(body.ref, 'refs/heads/jbots-updates');
      current = pending;
    }
    return { sha: 'next' };
  }
  const start = sign(1), next = sign(2);
  await publishPreview(start, key, api);
  await assert.rejects(publishPreview(next, key, api, next), /changed during renewal/);
  await publishPreview(next, key, api);
  await publishPreview(next, key, api);
  await assert.rejects(publishPreview(start, key, api), /sequence/);
  assert.equal(calls.length, 6);
  assert.deepEqual(calls.at(-1), ['refs/heads/jbots-updates', 'PATCH']);
  await assert.rejects(publishPreview(next, key, async () => ({ ref: 'refs/heads/develop' })));
});
