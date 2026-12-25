import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const MAX_SIGNATURE_BYTES = 4096;
const MAX_SIGNATURE_BASE64 = 4 * Math.ceil(MAX_SIGNATURE_BYTES / 3);

function decodeBase64(value, maxLength, label) {
  if (typeof value !== 'string' || value.length === 0 || value.length > maxLength) {
    throw new Error(`Invalid ${label} size or type`);
  }
  const bytes = Buffer.from(value, 'base64');
  if (bytes.toString('base64') !== value) {
    throw new Error(`Invalid ${label} Base64`);
  }
  return bytes;
}

function checkPublicKey(publicKey) {
  const bytes = decodeBase64(publicKey, 56, 'Minisign public key');
  if (bytes.length !== 42 || bytes.toString('latin1', 0, 2) !== 'Ed') {
    throw new Error('Expected a 42-byte Ed Minisign public key');
  }
}

function checkSignature(bytes) {
  if (bytes.length === 0 || bytes.length > MAX_SIGNATURE_BYTES) {
    throw new Error('Invalid Minisign signature size');
  }
  const lines = bytes.toString('latin1').split(/\r?\n/);
  if (lines.at(-1) === '') lines.pop();
  if (lines.length !== 4 || !lines[0].startsWith('untrusted comment: ')
      || !lines[2].startsWith('trusted comment: ')
      || lines.some(line => /[\x00-\x08\x0a-\x1f\x7f]/.test(line))) {
    throw new Error('Invalid Minisign signature format');
  }
  const signature = decodeBase64(lines[1], 100, 'Minisign file signature');
  const global = decodeBase64(lines[3], 88, 'Minisign global signature');
  if (signature.length !== 74 || global.length !== 64) {
    throw new Error('Invalid Minisign signature format');
  }
  // Minisign marks prehashed signatures ED and legacy signatures Ed.
  if (signature.toString('latin1', 0, 2) !== 'ED') {
    throw new Error('Expected a prehashed (ED) Minisign signature');
  }
}

function filePath(path, label) {
  if (typeof path !== 'string' || path.length === 0 || path.includes('\0')) {
    throw new Error(`Invalid ${label} path`);
  }
  const absolute = resolve(path);
  if (!statSync(absolute, { throwIfNoEntry: false })?.isFile()) {
    throw new Error(`Expected a regular file for ${label}`);
  }
  return absolute;
}

function minisign(action, args) {
  const { error, status } = spawnSync('minisign', args, { stdio: 'ignore', windowsHide: true });
  if (error?.code === 'ENOENT') throw new Error('Minisign CLI is required on PATH', { cause: error });
  if (error || status !== 0) throw new Error(`Minisign ${action} failed`);
}

function withSignaturePath(callback) {
  const dir = mkdtempSync(join(tmpdir(), 'jbots-update-signature-'));
  try {
    return callback(join(dir, 'update.minisig'));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function verify(path, signaturePath, publicKey) {
  minisign('verification', ['-V', '-m', path, '-x', signaturePath, '-P', publicKey]);
}

export function signFile(path, secretKeyPath, publicKey) {
  checkPublicKey(publicKey);
  const target = filePath(path, 'update asset');
  const secret = filePath(secretKeyPath, 'Minisign secret key');
  return withSignaturePath(signaturePath => {
    minisign('signing', ['-S', '-m', target, '-s', secret, '-x', signaturePath, '-t', 'JBots update']);
    if (statSync(signaturePath).size > MAX_SIGNATURE_BYTES) {
      throw new Error('Invalid Minisign signature size');
    }
    const bytes = readFileSync(signaturePath);
    checkSignature(bytes);
    verify(target, signaturePath, publicKey);
    return bytes.toString('base64');
  });
}

export function verifyFile(path, signature, publicKey) {
  checkPublicKey(publicKey);
  const bytes = decodeBase64(signature, MAX_SIGNATURE_BASE64, 'Minisign signature');
  checkSignature(bytes);
  const target = filePath(path, 'update asset');
  withSignaturePath(signaturePath => {
    writeFileSync(signaturePath, bytes, { flag: 'wx', mode: 0o600 });
    verify(target, signaturePath, publicKey);
  });
}
