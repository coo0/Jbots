import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstatSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { verifyInput, recheckPublicBytes } from './update-input.mjs';
import { signFile, verifyFile } from './update-signature.mjs';
import { hasNativeArchives, isNativeArchive, nativeArchives, nativePayload, validateNativePayload } from './native-manifest.mjs';

const lifetime = 30 * 86400;
const now = () => Math.floor(Date.now() / 1000);
const keyId = key => createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex');
const packagePath = (root, name) => join(root, 'jbots-release', name);

function isDesktopPackage({ platform, kind }) {
  return (platform === 'linux-x64' && kind === 'appimage')
    || (platform === 'windows-x64' && (kind === 'exe' || kind === 'zip'))
    || ((platform === 'macos-arm64' || platform === 'macos-x64') && kind === 'dmg');
}

export function assertPreviewModes(assets) {
  assert(assets.every(asset => asset.mode === 'manual' ||
    (asset.mode === 'interactive' && isDesktopPackage(asset))), 'Unsupported preview package mode');
}

const packageKind = name => name.split('.').pop().toLowerCase();

export function desktopInteractive(record) {
  return record.files.filter(({ platform, name }) => isDesktopPackage({ platform, kind: packageKind(name) }))
    .map(file => file.name);
}

function payload(record, { sequence, issuedAt, paused, rollout }, signature, interactive = []) {
  assert(Number.isSafeInteger(sequence) && sequence > 0, 'Invalid sequence');
  assert(Number.isSafeInteger(issuedAt) && issuedAt > 0 && issuedAt <= now() && issuedAt + lifetime > now(), 'Invalid issue date');
  assert(typeof paused === 'boolean' && Number.isInteger(rollout) && rollout >= 0 && rollout <= 100, 'Invalid rollout');
  const { channel, version, notes, build } = record.release;
  assert.equal(channel, 'preview');
  const supported = new Set(desktopInteractive(record));
  // Retain explicit APK opt-in in the standalone signing API; never in production preview.
  for (const { platform, name } of record.files) {
    if (platform === 'android' && packageKind(name) === 'apk') supported.add(name);
  }
  assert(Array.isArray(interactive) && interactive.every(name => supported.has(name)), 'Unsupported interactive package');
  const assets = record.files.filter(file => !isNativeArchive(file.name)).map(({ platform, name, version, signing, size, sha256 }, i) => {
    const identity = platform === 'android' ? 'com.jbots.mobile' : platform === 'fnos' ? 'jbots-relay' : 'com.jbots.desktop';
    assert(size <= 512 * 1024 * 1024, `Package exceeds update limit: ${name}`);
    return { platform, name, version, signing, size, sha256, kind: packageKind(name),
      mode: interactive.includes(name) ? 'interactive' : 'manual', identity, build: platform === 'android' ? build : 0, signature: signature(name, i) };
  });
  return { schemaVersion: 1, product: 'jbots', channel, sequence, issuedAt, expiresAt: issuedAt + lifetime,
    version, tag: `jbots-v${version}`, notes, paused, rollout, assets };
}

// Sign exact bytes, not a parsed/reserialized object. The caller owns the key and scratch directory.
export function signCatalogPair(root, record, { sequence, issuedAt = now(), paused, rollout, interactive = [] }, dir, secret, publicKey) {
  const signPackage = name => signFile(packagePath(root, name), secret, publicKey);
  const content = payload(record, { sequence, issuedAt, paused, rollout }, signPackage, interactive);
  const catalog = signPayload(content, dir, secret, publicKey);
  const desktop = hasNativeArchives(record) ? signPayload(nativePayload(content, (platform, name) => {
    const file = record.files.find(file => file.name === name && file.platform === platform && file.version === content.version);
    assert(file, `Missing macOS archive: ${name}`);
    return { ...file, signature: signPackage(name) };
  }), dir, secret, publicKey, 'desktop-payload') : undefined;
  return { catalog, desktop };
}

export function signPayload(content, dir, secret, publicKey, filename = 'payload') {
  const bytes = Buffer.from(JSON.stringify(content));
  const path = join(dir, filename);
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
    return { ...signCatalogPair(root, record, { sequence, issuedAt, paused, rollout, interactive }, dir, secret, publicKey), publicKey };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export function readManifestFile(file, optional = false) {
  const stat = lstatSync(file, { throwIfNoEntry: false });
  if (!stat && optional) return undefined;
  assert(stat?.isFile() && stat.size <= 65536, 'Expected a regular update manifest');
  return readFileSync(file, 'utf8');
}

export function verifyPayload(catalog, publicKey) {
  assert(Buffer.byteLength(catalog) <= 65536, 'Oversized catalog');
  const envelope = JSON.parse(catalog);
  assert.equal(catalog, JSON.stringify(envelope), 'Non-canonical envelope');
  assert.deepEqual(Object.keys(envelope), ['keyId', 'payloadBase64', 'signature']);
  assert.equal(envelope.keyId, keyId(publicKey), 'Wrong update key');
  const bytes = Buffer.from(envelope.payloadBase64, 'base64');
  assert(bytes.length <= 49152 && bytes.toString('base64') === envelope.payloadBase64, 'Invalid catalog payload encoding');
  const dir = mkdtempSync(join(tmpdir(), 'jbots-check-'));
  try {
    const path = join(dir, 'payload');
    writeFileSync(path, bytes, { flag: 'wx' });
    verifyFile(path, envelope.signature, publicKey);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  const data = JSON.parse(bytes);
  assert(bytes.equals(Buffer.from(JSON.stringify(data))), 'Non-canonical catalog payload');
  return data;
}

export function verifyCatalog(root, record, catalog, publicKey, interactive = [], { allowManual = false } = {}) {
  const data = verifyPayload(catalog, publicKey);
  const modes = allowManual && data.assets.every(asset => asset.mode === 'manual') ? [] : interactive;
  const expected = payload(record, data, (name, i) => {
    const signature = data.assets[i].signature;
    verifyFile(packagePath(root, name), signature, publicKey);
    return signature;
  }, modes);
  assert.equal(JSON.stringify(data), JSON.stringify(expected), 'Update catalog does not match verified release');
  return data;
}

export function verifiedNative(desktop, preview, publicKey) {
  return validateNativePayload(verifyPayload(desktop, publicKey), preview);
}

export function verifyNativeManifest(root, record, desktop, preview, publicKey) {
  assert.equal(desktop !== undefined, hasNativeArchives(record), 'Unexpected or missing desktop manifest');
  if (desktop === undefined) return;
  for (const archive of nativeArchives(verifiedNative(desktop, preview, publicKey))) {
    const file = record.files.find(({ name }) => name === archive.name);
    assert(file && file.sha256 === archive.sha256 && file.size === archive.size, `Desktop archive mismatch: ${archive.name}`);
    verifyFile(packagePath(root, archive.name), archive.signature, publicKey);
  }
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
  const desktopFile = join(out, 'desktop.json');
  if (action === 'dry-run') {
    const { catalog, desktop, publicKey } = dryRun(root, record, { sequence: Number(process.env.GITHUB_RUN_ID ?? 1) });
    verifyNativeManifest(root, record, desktop, verifyCatalog(root, record, catalog, publicKey), publicKey);
    writeFileSync(file, catalog, { flag: 'wx' });
    if (desktop !== undefined) writeFileSync(desktopFile, desktop, { flag: 'wx' });
    writeFileSync(key, publicKey, { flag: 'wx' });
  } else {
    const publicKey = readFileSync(key, 'utf8');
    const desktop = readManifestFile(desktopFile, true);
    verifyNativeManifest(root, record, desktop, verifyCatalog(root, record, readFileSync(file, 'utf8'), publicKey), publicKey);
  }
  console.log(`Dry run only: verified ${record.files.length} packages and signed update manifests. No channel changed.`);
}
