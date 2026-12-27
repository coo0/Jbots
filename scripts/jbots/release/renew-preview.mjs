import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync, appendFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readPreviewPublicKey } from '../shared/services.mjs';
import { anonymousGitApi, readPreviewHead, verified, validateTransition } from './preview-channel.mjs';
import { takeSecret } from './preview-catalog.mjs';
import { assertPreviewModes, readManifestFile, signPayload, verifiedNative } from './update-catalog.mjs';
import { nativeArchives, releaseUrl } from './native-manifest.mjs';
import { checkDownloads } from './update-input.mjs';

const day = 86400;
const now = () => Math.floor(Date.now() / 1000);

export function due(data, time = now()) {
  assert(Number.isSafeInteger(data.issuedAt) && Number.isSafeInteger(data.expiresAt) &&
    data.issuedAt <= time && data.expiresAt > data.issuedAt && data.expiresAt - data.issuedAt <= 30 * day);
  assert(/^\d+\.\d+\.\d+$/.test(data.version) && data.tag === `jbots-v${data.version}`);
  assertPreviewModes(data.assets);
  return data.expiresAt - time < 10 * day;
}

// Use only the authenticated channel, not the possibly newer checkout or expiring CI artifacts.
export async function checkRelease(data, request = fetch, desktop) {
  const response = await request(`https://api.github.com/repos/coo0/Jbots/releases/tags/${data.tag}`,
    { redirect: 'error', signal: AbortSignal.timeout(30000) });
  assert.equal(response.status, 200, 'Published release unavailable');
  const info = await response.json();
  assert(info.tag_name === data.tag && info.draft === false && info.prerelease === true);
  assert(data.assets.length === 7);
  const archives = desktop === undefined ? [] : nativeArchives(desktop);
  const files = new Map([...data.assets, ...archives].map(a => [a.name, a]));
  assert(files.size === 7 + archives.length && !files.has('SHA256SUMS') && info.assets.length === files.size + 1);
  const remaining = new Set([...files.keys(), 'SHA256SUMS']);
  for (const a of info.assets) {
    assert(remaining.delete(a.name) && /^[\w.-]+$/.test(a.name) && a.state === 'uploaded' &&
      a.browser_download_url === releaseUrl(data.tag, a.name));
    assert(Number.isSafeInteger(a.size) && a.size > 0 && /^sha256:[a-f0-9]{64}$/.test(a.digest));
    if (a.name === 'SHA256SUMS') assert(a.size <= 16384);
    else {
      const file = files.get(a.name);
      assert(a.size === file.size && a.size <= 512 * 1024 * 1024 && a.digest === `sha256:${file.sha256}`, 'Published package mismatch');
    }
  }
  const chunks = [];
  await checkDownloads(info.assets, request, (asset, chunk) => {
    if (asset.name === 'SHA256SUMS') chunks.push(chunk);
  });
  const sums = Buffer.concat(chunks).toString('utf8').trimEnd().split(/\r?\n/);
  assert.deepEqual(sums.sort(), [...files.values()].map(a => `${a.sha256}  ${a.name}`).sort(), 'SHA256SUMS mismatch');
}

export function renew(data, time = now()) {
  assert(due(data, time), 'Not due for renewal');
  assert(Number.isSafeInteger(data.sequence + 1));
  return { ...data, sequence: data.sequence + 1, issuedAt: time, expiresAt: time + 30 * day };
}

async function main(action) {
  const secret = takeSecret(action, process.env);
  const key = readPreviewPublicKey(fileURLToPath(new URL('../../../', import.meta.url)));
  try {
    const snapshot = action === 'check' ? await readPreviewHead(anonymousGitApi) : {
      previous: readManifestFile('original.json'), previousDesktop: readManifestFile('original-desktop.json', true),
    };
    const { previous: text, previousDesktop: desktop } = snapshot;
    assert(text, 'No published preview to renew');
    const old = verified(text, key);
    const native = desktop === undefined ? undefined : verifiedNative(desktop, old, key);
    const transition = { desktop, previousDesktop: desktop };
    if (action === 'check') {
      const needed = due(old);
      console.log(`Preview ${old.version} expires ${new Date(old.expiresAt * 1000).toISOString()}, renewal: ${needed}`);
      if (needed) {
        await checkRelease(old, fetch, native);
        writeFileSync('original.json', text, { flag: 'wx' });
        if (desktop !== undefined) writeFileSync('original-desktop.json', desktop, { flag: 'wx' });
      }
      appendFileSync(process.env.GITHUB_OUTPUT, `due=${needed}\n`);
    } else if (action === 'sign') {
      const dir = mkdtempSync(join(tmpdir(), 'jbots-renew-'));
      try {
        const path = join(dir, 'key');
        writeFileSync(path, secret, { mode: 0o600, flag: 'wx' });
        const signed = signPayload(renew(old), dir, path, key);
        validateTransition(signed, key, text, undefined, undefined, transition);
        writeFileSync('renewed.json', signed, { flag: 'wx' });
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    } else {
      assert.equal(action, 'verify');
      const next = validateTransition(readManifestFile('renewed.json'), key, text, undefined, undefined, transition);
      assert.deepEqual(next, renew(old, next.issuedAt));
      await checkRelease(old, fetch, native);
    }
  } finally {
    secret?.fill(0);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main(process.argv[2]);
