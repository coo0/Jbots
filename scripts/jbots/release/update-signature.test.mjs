import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { signFile, verifyFile } from './update-signature.mjs';

const cliOptions = { stdio: 'ignore', windowsHide: true };

function testKey(dir, name) {
  const secret = join(dir, `${name}.key`);
  const pub = join(dir, `${name}.pub`);
  execFileSync('minisign', ['-G', '-W', '-s', secret, '-p', pub], cliOptions);
  return { secret, publicKey: readFileSync(pub, 'utf8').split(/\r?\n/)[1] };
}

function changeSignature(signature, edit) {
  const lines = Buffer.from(signature, 'base64').toString('utf8').split(/\r?\n/);
  const bytes = Buffer.from(lines[1], 'base64');
  edit(bytes);
  lines[1] = bytes.toString('base64');
  return Buffer.from(lines.join('\n')).toString('base64');
}

test('rejects malformed keys and oversized signatures before invoking Minisign', () => {
  const fakeKey = Buffer.alloc(42);
  fakeKey.write('Ed');
  const publicKey = fakeKey.toString('base64');
  for (const invalid of [null, '', `${publicKey}\n`, `untrusted comment: key\n${publicKey}`, 'ZQ==']) {
    assert.throws(() => verifyFile('unused', 'unused', invalid), /Minisign public key/);
  }
  fakeKey.write('ED');
  assert.throws(() => signFile('unused', 'unused', fakeKey.toString('base64')), /42-byte Ed/);
  assert.throws(() => verifyFile('unused', '!!!!', publicKey), /signature Base64/);
  for (const size of [4097, 4099]) {
    const oversized = Buffer.alloc(size).toString('base64');
    assert.throws(() => verifyFile('unused', oversized, publicKey), /signature size/);
  }
});

test('signs and verifies with generated keys without modifying existing sidecars', t => {
  const probe = spawnSync('minisign', ['-v'], cliOptions);
  if (probe.error?.code === 'ENOENT') return t.skip('Minisign CLI not found on PATH');
  assert.ifError(probe.error);

  const dir = mkdtempSync(join(tmpdir(), 'jbots minisign test '));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const { secret, publicKey } = testKey(dir, 'signer');
  const other = testKey(dir, 'other');
  const target = join(dir, '-update asset.bin');
  const sidecar = `${target}.minisig`;
  const asset = Buffer.from([0, 1, 2, 255]);
  writeFileSync(target, asset);
  writeFileSync(sidecar, 'existing sidecar');

  const signature = signFile(target, secret, publicKey);
  assert.match(Buffer.from(signature, 'base64').toString(), /^untrusted comment: /);
  assert.equal(verifyFile(target, signature, publicKey), undefined);
  assert.deepEqual(readFileSync(target), asset);

  assert.throws(() => verifyFile(target, signature, other.publicKey), /verification failed/);
  assert.throws(() => signFile(target, other.secret, publicKey), /verification failed/);
  assert.throws(() => verifyFile(target, `${signature}\n`, publicKey), /signature (Base64|size)/);
  const corrupted = changeSignature(signature, bytes => { bytes[10] ^= 1; });
  assert.throws(() => verifyFile(target, corrupted, publicKey), /verification failed/);
  const legacy = changeSignature(signature, bytes => { bytes.write('Ed'); });
  assert.throws(() => verifyFile(target, legacy, publicKey), /prehashed/);

  writeFileSync(target, Buffer.from([0, 1, 3, 255]));
  assert.throws(() => verifyFile(target, signature, publicKey), /verification failed/);
  assert.equal(readFileSync(sidecar, 'utf8'), 'existing sidecar');
});
