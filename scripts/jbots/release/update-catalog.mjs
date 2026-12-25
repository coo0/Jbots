import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyInput, recheckPublicBytes } from './update-input.mjs';
import { signFile, verifyFile } from './update-signature.mjs';

const lifetime = 30 * 86400;
const now = () => Math.floor(Date.now() / 1000);
const keyId = key => createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex');
const packagePath = (root, name) => join(root, 'jbots-release', name);

function payload(record, { sequence, issuedAt, paused, rollout }, signature, interactive = []) {
  assert(Number.isSafeInteger(sequence) && sequence > 0, 'Invalid sequence');
  assert(Number.isSafeInteger(issuedAt) && issuedAt > 0 && issuedAt <= now() && issuedAt + lifetime > now(), 'Invalid issue date');
  assert(typeof paused === 'boolean' && Number.isInteger(rollout) && rollout >= 0 && rollout <= 100, 'Invalid rollout');
  const { channel, version, notes, build } = record.release;
  assert.equal(channel, 'preview');
  assert(Array.isArray(interactive) && interactive.every(name => record.files.some(file => file.name === name &&
    /(?:\.AppImage|-windows-x64-portable\.zip|\.apk)$/.test(name))), 'Unsupported interactive package');
  const assets = record.files.map(({ platform, name, version, signing, size, sha256 }, i) => {
    const identity = platform === 'android' ? 'com.jbots.mobile' : platform === 'fnos' ? 'jbots-relay' : 'com.jbots.desktop';
    assert(size <= 512 * 1024 * 1024, `Package exceeds update limit: ${name}`);
    return { platform, name, version, signing, size, sha256, kind: name.split('.').pop().toLowerCase(),
      mode: interactive.includes(name) ? 'interactive' : 'manual', identity, build: platform === 'android' ? build : 0, signature: signature(name, i) };
  });
  return { schemaVersion: 1, product: 'jbots', channel, sequence, issuedAt, expiresAt: issuedAt + lifetime,
    version, tag: `jbots-v${version}`, notes, paused, rollout, assets };
}

// Sign exact bytes, not a parsed/reserialized object. The caller owns the key and scratch directory.
export function signCatalog(root, record, { sequence, issuedAt = now(), paused, rollout, interactive = [] }, dir, secret, publicKey) {
  const content = payload(record, { sequence, issuedAt, paused, rollout }, name => signFile(packagePath(root, name), secret, publicKey), interactive);
  return signPayload(content, dir, secret, publicKey);
}

export function signPayload(content, dir, secret, publicKey) {
  const bytes = Buffer.from(JSON.stringify(content));
  const path = join(dir, 'payload');
  writeFileSync(path, bytes, { flag: 'wx' });
  return JSON.stringify({ keyId: keyId(publicKey), payloadBase64: bytes.toString('base64'), signature: signFile(path, secret, publicKey) });
}

export function dryRun(root, record, { sequence = 1, issuedAt = now(), paused = false, rollout = 100, interactive = [] } = {}) {
  const dir = mkdtempSync(join(tmpdir(), 'jbots-dry-run-'));
  try {
    const secret = join(dir, 'test.key');
    const pub = join(dir, 'test.pub');
    execFileSync('minisign', ['-G', '-W', '-s', secret, '-p', pub], { windowsHide: true, stdio: 'ignore' });
    const publicKey = readFileSync(pub, 'utf8').trim().split(/\r?\n/).at(-1);
    const catalog = signCatalog(root, record, { sequence, issuedAt, paused, rollout, interactive }, dir, secret, publicKey);
    return { catalog, publicKey };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export function verifyCatalog(root, record, catalog, publicKey, interactive = []) {
  assert(Buffer.byteLength(catalog) <= 65536, 'Oversized catalog');
  const envelope = JSON.parse(catalog);
  assert.equal(catalog, JSON.stringify(envelope), 'Non-canonical envelope');
  assert.deepEqual(Object.keys(envelope), ['keyId', 'payloadBase64', 'signature']);
  assert.equal(envelope.keyId, keyId(publicKey), 'Wrong update key');
  const bytes = Buffer.from(envelope.payloadBase64, 'base64');
  assert.equal(bytes.toString('base64'), envelope.payloadBase64);
  const dir = mkdtempSync(join(tmpdir(), 'jbots-check-'));
  try {
    const path = join(dir, 'payload');
    writeFileSync(path, bytes, { flag: 'wx' });
    verifyFile(path, envelope.signature, publicKey);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  const data = JSON.parse(bytes);
  const expected = payload(record, data, (name, i) => {
    const signature = data.assets[i].signature;
    verifyFile(packagePath(root, name), signature, publicKey);
    return signature;
  }, interactive);
  assert(bytes.equals(Buffer.from(JSON.stringify(expected))), 'Update catalog does not match verified release');
  return data;
}

export async function recheckPublicPreview(record, id, request = fetch) {
  assert(typeof id === 'string' && /^[1-9]\d*$/.test(id) && Number.isSafeInteger(Number(id)), 'Invalid PUBLIC_RELEASE_ID');
  const response = await request(`https://api.github.com/repos/coo0/Jbots/releases/${id}`, { redirect: 'error', signal: AbortSignal.timeout(30000) });
  assert(response.status === 200, `Public release unavailable: ${response.status}`);
  await recheckPublicBytes(await response.json(), record, id, request);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [action, root, out] = process.argv.slice(2);
  assert(['dry-run', 'verify'].includes(action) && root && out, 'Expected dry-run|verify <bundle> <output-directory>');
  const record = await verifyInput(root);
  const { PUBLIC_RELEASE_ID: id } = process.env;
  if (id) await recheckPublicPreview(record, id);
  const file = join(out, 'preview.json');
  const key = join(out, 'test.pub');
  if (action === 'dry-run') {
    const { catalog, publicKey } = dryRun(root, record, { sequence: Number(process.env.GITHUB_RUN_ID ?? 1) });
    verifyCatalog(root, record, catalog, publicKey);
    writeFileSync(file, catalog, { flag: 'wx' });
    writeFileSync(key, publicKey, { flag: 'wx' });
  } else {
    verifyCatalog(root, record, readFileSync(file, 'utf8'), readFileSync(key, 'utf8'));
  }
  console.log(`Dry run only: verified ${record.files.length} packages and signed preview catalog. No channel changed.`);
}
