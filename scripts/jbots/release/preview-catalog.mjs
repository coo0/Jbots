// Protected preview job only. Neither this command nor its verifier can change a channel.
import assert from 'node:assert/strict';
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { desktopInteractive, readManifestFile, recheckPublicPreview, signCatalogPair, verifyCatalog, verifyNativeManifest } from './update-catalog.mjs';
import { hasNativeArchives } from './native-manifest.mjs';
import { verifyInput } from './update-input.mjs';
import { readPreviewPublicKey } from '../shared/services.mjs';
import { readPreviewHead, retiredPreview, validateTransition } from './preview-channel.mjs';

export function previewSettings(env, requirePublicId = true) {
  const { PUBLIC_RELEASE_ID: id, PREVIEW_SEQUENCE: sequence, PREVIEW_ROLLOUT: rollout, PREVIEW_PAUSED: paused } = env;
  const required = [['PREVIEW_SEQUENCE', sequence]];
  if (requirePublicId) required.unshift(['PUBLIC_RELEASE_ID', id]);
  for (const [field, value] of required) {
    assert(typeof value === 'string' && /^[1-9]\d*$/.test(value) && Number.isSafeInteger(Number(value)), `Invalid ${field}`);
  }
  assert(typeof rollout === 'string' && /^(?:0|[1-9]\d?|100)$/.test(rollout), 'Invalid PREVIEW_ROLLOUT');
  assert(paused === 'true' || paused === 'false', 'Invalid PREVIEW_PAUSED');
  return { id, sequence: Number(sequence), rollout: Number(rollout), paused: paused === 'true' };
}

export function takeSecret(action, env) {
  const encoded = env.JBOTS_PREVIEW_SECRET_B64;
  delete env.JBOTS_PREVIEW_SECRET_B64;
  if (action !== 'sign') {
    assert(encoded === undefined, 'Verification must not receive a signing key');
    return;
  }
  assert(encoded && encoded.length <= 8192, 'Missing or oversized preview signing key');
  const bytes = Buffer.from(encoded, 'base64');
  if (bytes.toString('base64') !== encoded) {
    bytes.fill(0);
    throw new Error('Invalid preview signing key encoding');
  }
  return bytes;
}

export function signPreview(root, record, { sequence, rollout, paused }, secret, publicKey) {
  const dir = mkdtempSync(join(tmpdir(), 'jbots-preview-'));
  try {
    const path = join(dir, 'preview.key');
    writeFileSync(path, secret, { flag: 'wx', mode: 0o600 });
    return signCatalogPair(root, record, { sequence, rollout, paused, interactive: desktopInteractive(record) }, dir, path, publicKey);
  } finally {
    secret.fill(0);
    rmSync(dir, { recursive: true, force: true });
  }
}

export function verifyPreview(root, record, settings, catalog, publicKey, { allowManual = true } = {}) {
  const data = verifyCatalog(root, record, catalog, publicKey, desktopInteractive(record), { allowManual });
  for (const field of ['sequence', 'rollout', 'paused']) {
    assert.equal(data[field], settings[field], `Preview ${field} mismatch`);
  }
  return data;
}

export async function preflightPreview(root, catalog, env = process.env,
  publicKey = readPreviewPublicKey(fileURLToPath(new URL('../../../', import.meta.url))), retired = retiredPreview(), desktop) {
  const settings = previewSettings(env, false);
  // Package structure was checked in the read-only signing job. Rebind the
  // release bytes and metadata here without running package inspectors with write access.
  const record = await verifyInput(root, { inspect: false });
  const preview = verifyPreview(root, record, settings, catalog, publicKey);
  verifyNativeManifest(root, record, desktop, preview, publicKey);
  return async gitApi => {
    const { previous, previousDesktop } = await readPreviewHead(gitApi);
    validateTransition(catalog, publicKey, previous, undefined, retired, { desktop, previousDesktop });
  };
}

async function main([action, root, out, ...extra]) {
  // Strip the secret before any archive inspection, network IO or child process.
  const staging = action === 'sign-candidate';
  const secret = takeSecret(staging ? 'sign' : action, process.env);
  try {
    assert(['sign', 'sign-candidate', 'verify'].includes(action) && root && out && !extra.length,
      'Expected sign|sign-candidate|verify <bundle> <output-directory>');
    if (!staging && process.env.PUBLIC_RELEASE_ID === 'by-tag') {
      const { release } = await import('./version.mjs');
      const response = await fetch(`https://api.github.com/repos/coo0/Jbots/releases/tags/jbots-v${release.version}`, {
        redirect: 'error', signal: AbortSignal.timeout(30000),
      });
      assert(response.ok, `Cannot resolve public preview: ${response.status}`);
      process.env.PUBLIC_RELEASE_ID = String((await response.json()).id);
    }
    const settings = previewSettings(process.env, !staging);
    const publicKey = readPreviewPublicKey(fileURLToPath(new URL('../../../', import.meta.url)));
    const file = join(out, 'preview.json');
    const desktopFile = join(out, 'desktop.json');
    if (secret) mkdirSync(out, { recursive: true });
    assert(lstatSync(out).isDirectory(), 'Invalid preview output directory');
    const record = await verifyInput(root);
    const native = hasNativeArchives(record);
    assert.deepEqual(readdirSync(out).sort(), secret ? [] : native ? ['desktop.json', 'preview.json'] : ['preview.json'],
      'Unexpected preview output files');
    if (!staging) await recheckPublicPreview(record, settings.id);
    const { catalog, desktop } = secret ? signPreview(root, record, settings, secret, publicKey) : {
      catalog: readManifestFile(file), desktop: native ? readManifestFile(desktopFile) : undefined,
    };
    const preview = verifyPreview(root, record, settings, catalog, publicKey, { allowManual: !secret });
    verifyNativeManifest(root, record, desktop, preview, publicKey);
    if (secret) {
      writeFileSync(file, catalog, { flag: 'wx' });
      if (desktop !== undefined) writeFileSync(desktopFile, desktop, { flag: 'wx' });
    }
    const label = staging ? 'preview candidate' : `public preview ${settings.id}`;
    console.log(`Verified ${label}, sequence ${settings.sequence}. No channel changed.`);
  } finally {
    secret?.fill(0);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main(process.argv.slice(2));
}
