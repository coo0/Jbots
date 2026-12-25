// Offline authenticity check only. Supply an independently trusted Minisign public
// key, not a key returned with the FPK or displayed by the HTTP admin console.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream, lstatSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { verifyFile } from '../release/update-signature.mjs';

const [catalog, file, key] = process.argv.slice(2);
assert(catalog && file && key, 'Usage: node verify-fpk.mjs preview.json package.fpk TRUSTED_PUBLIC_KEY');
const info = lstatSync(catalog);
assert(info.isFile() && info.size <= 65536, 'Invalid catalog file');
const raw = readFileSync(catalog, 'utf8');
const envelope = JSON.parse(raw);
assert.equal(raw, JSON.stringify(envelope), 'Non-canonical catalog');
assert.equal(envelope.keyId, createHash('sha256').update(Buffer.from(key, 'base64')).digest('hex'), 'Unexpected signer');
const bytes = Buffer.from(envelope.payloadBase64, 'base64');
assert(bytes.length <= 49152 && bytes.toString('base64') === envelope.payloadBase64, 'Invalid payload');
const dir = mkdtempSync(join(tmpdir(), 'jbots-fpk-'));
try {
  const path = join(dir, 'payload');
  writeFileSync(path, bytes, { flag: 'wx', mode: 0o600 });
  verifyFile(path, envelope.signature, key);
} finally {
  rmSync(dir, { recursive: true, force: true });
}
const data = JSON.parse(bytes.toString('utf8'));
assert(bytes.equals(Buffer.from(JSON.stringify(data))), 'Non-canonical payload');
const now = Math.floor(Date.now() / 1000);
assert(data.schemaVersion === 1 && data.product === 'jbots' && data.channel === 'preview' &&
  data.paused === false && data.rollout === 100 && Number.isSafeInteger(data.issuedAt) &&
  Number.isSafeInteger(data.expiresAt) && data.issuedAt <= now && now < data.expiresAt &&
  data.expiresAt - data.issuedAt <= 30 * 86400, 'Unavailable, expired or partial rollout');
const matches = data.assets.filter(asset => asset.platform === 'fnos');
assert.equal(matches.length, 1, 'Expected one FPK');
const [asset] = matches;
assert(asset.kind === 'fpk' && asset.identity === 'jbots-relay' && asset.mode === 'manual' &&
  /^\d+\.\d+\.\d+$/.test(asset.version) && asset.name === `JBots-Server-${asset.version}-x86_64-debug.fpk` &&
  asset.name === basename(file), 'Unexpected FPK identity or filename');
const pkg = lstatSync(file);
assert(pkg.isFile() && pkg.size > 0 && pkg.size <= 512 * 1024 * 1024 && pkg.size === asset.size, 'Invalid FPK size');
const hash = createHash('sha256');
for await (const chunk of createReadStream(file)) hash.update(chunk);
assert.equal(hash.digest('hex'), asset.sha256, 'FPK digest differs');
verifyFile(file, asset.signature, key);
console.log(`Verified JBots FPK ${asset.version}, SHA256 ${asset.sha256}. Confirm a newer version in fnOS before installation.`);
