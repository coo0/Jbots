import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { lstatSync, readFileSync, readdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checksums, hosts, manifest, packages, platformInfo } from './collect.mjs';
import { release } from './version.mjs';

const apk = packages.find(name => name.endsWith('.apk'));
const fpk = packages.find(name => name.endsWith('.fpk'));
const expected = new Map([
  ...Object.keys(hosts).flatMap(platform => platformInfo(platform).files.map(name =>
    [name, { platform, version: release.desktop, signing: 'not-certified' }])),
  [apk, { platform: 'android', version: release.android, signing: 'jbots-debug-v2-v3' }],
  [fpk, { platform: 'fnos', version: release.fnos, signing: 'unsigned' }],
]);
const platforms = [...Object.keys(hosts), 'android', 'fnos'];
const positive = value => Number.isSafeInteger(value) && value > 0;
const sha256 = /^[0-9a-f]{64}$/;
const maxUpdateSize = 512 * 1024 * 1024;
const tag = `jbots-v${release.version}`;
const script = name => fileURLToPath(new URL(name, import.meta.url));

function validateRecord(record) {
  assert.equal(record?.schemaVersion, 1, 'Unsupported release manifest');
  assert.deepEqual(record.release, release, 'Release configuration mismatch');
  assert.deepEqual(Object.keys(record.sources ?? {}).sort(), [...platforms].sort(), 'Unexpected source platforms');
  const ids = new Set();
  const commits = new Map();
  for (const platform of platforms) {
    const source = record.sources[platform];
    assert.deepEqual(Object.keys(source ?? {}).sort(), ['artifact', 'digest', 'id', 'run', 'sha'], `Unexpected source fields: ${platform}`);
    const { run, sha, artifact, id, digest } = source;
    assert(positive(run) && positive(id) && !ids.has(id) && typeof sha === 'string' && /^[0-9a-f]{40}$/.test(sha) &&
      typeof digest === 'string' && /^sha256:[0-9a-f]{64}$/.test(digest), `Invalid or duplicate source: ${platform}`);
    assert(!commits.has(run) || commits.get(run) === sha, `Conflicting commit for run ${run}`);
    commits.set(run, sha);
    ids.add(id);
    if (platform === 'android') assert.match(artifact, new RegExp(`^JBots-Android-ARM64-signed-${release.build}-[1-9]\\d*$`));
    else assert.equal(artifact, platform === 'fnos' ? `jbots-fnos-${release.fnos}-x86_64` : `jbots-desktop-${release.desktop}-${platform}`);
  }

  assert(Array.isArray(record.files) && record.files.length === expected.size, 'Unexpected package count');
  const files = new Map();
  const digests = new Set();
  for (const { name, platform, version, signing, size, sha256: digest } of record.files) {
    assert(expected.has(name) && !files.has(name), `Unknown or duplicate package: ${name}`);
    assert.deepEqual({ platform, version, signing }, expected.get(name), `Package identity or signing mismatch: ${name}`);
    assert(positive(size) && typeof digest === 'string' && sha256.test(digest) && !digests.has(digest),
      `Invalid package size or digest: ${name}`);
    assert(!name.endsWith('.app.tar.gz') || size <= maxUpdateSize, `Package exceeds update limit: ${name}`);
    digests.add(digest);
    files.set(name, { size, digest: `sha256:${digest}` });
  }
  const sums = [...packages].sort().map(name => `${files.get(name).digest.slice(7)}  ${name}\n`).join('');
  files.set(manifest, { size: Buffer.byteLength(sums), digest: `sha256:${createHash('sha256').update(sums).digest('hex')}` });
  return { files, sums };
}

export async function verifyInput(root, { inspect = true } = {}) {
  root = resolve(root);
  assert(lstatSync(root).isDirectory(), 'Invalid input directory');
  assert.deepEqual(readdirSync(root).sort(), ['jbots-release', 'release-manifest.json', 'release-notes.md'], 'Unexpected input files');
  const dir = join(root, 'jbots-release');
  const metadata = join(root, 'release-manifest.json');
  const notes = join(root, 'release-notes.md');
  assert(lstatSync(metadata).isFile() && lstatSync(notes).isFile(), 'Invalid release metadata files');
  assert(readFileSync(notes, 'utf8').trim(), 'Empty release notes');
  const record = JSON.parse(readFileSync(metadata, 'utf8'));
  const { files, sums } = validateRecord(record);
  assert(lstatSync(dir).isDirectory(), 'Invalid release directory');
  assert.deepEqual(readdirSync(dir).sort(), [...files.keys()].sort(), 'Unexpected release files');
  for (const [name, { size }] of files) {
    const stat = lstatSync(join(dir, name));
    assert(stat.isFile() && stat.size === size, `Invalid file or size mismatch: ${name}`);
  }
  assert.equal(readFileSync(join(dir, manifest), 'utf8'), sums, 'SHA256SUMS mismatch');
  assert.equal(await checksums(dir, packages), sums, 'Package checksum mismatch');
  // Structural checks never execute the downloaded packages. APK verification also
  // checks the certificate, manifest and alignment, using the existing Android tools.
  if (inspect) {
    const options = { windowsHide: true, stdio: ['ignore', 'inherit', 'inherit'] };
    execFileSync('python3', ['-I', script('./inspect-packages.py'), release.desktop, release.fnos], { ...options, cwd: dir });
    execFileSync('bash', [script('./verify-apk.sh'), join(dir, apk)], { ...options, cwd: script('../../../') });
  }
  return record;
}

// Only GET exact public release URLs after matching all metadata. No GitHub token follows redirects.
export async function recheckPublicBytes(info, record, id, request = fetch) {
  verifyPublicRelease(info, record, id);
  await checkDownloads(info.assets, request);
}

export async function checkDownloads(assets, request = fetch, onChunk = () => {}) {
  for (const asset of assets) {
    let url = asset.browser_download_url;
    const signal = AbortSignal.timeout(300000);
    for (let redirects = 0; ; redirects++) {
      const response = await request(url, { redirect: 'manual', signal });
      if ([301, 302, 303, 307, 308].includes(response.status)) {
        await response.body?.cancel();
        const location = response.headers.get('location');
        assert(location && redirects < 2, 'Invalid GitHub asset redirect');
        const next = new URL(location);
        assert(next.origin === 'https://release-assets.githubusercontent.com' && !next.username && !next.password &&
          next.pathname.startsWith('/github-production-release-asset/'), 'Unexpected asset host or path');
        url = next.href;
        continue;
      }
      assert.equal(response.status, 200, `Cannot fetch ${asset.name}`);
      const hash = createHash('sha256');
      let length = 0;
      for await (const chunk of response.body) {
        length += chunk.byteLength;
        assert(length <= asset.size, 'Oversized public asset');
        hash.update(chunk);
        onChunk(asset, chunk);
      }
      assert(length === asset.size && `sha256:${hash.digest('hex')}` === asset.digest, `Public bytes differ: ${asset.name}`);
      break;
    }
  }
}

export function verifyPublicRelease(info, record, id) {
  const releaseId = typeof id === 'string' && /^[1-9]\d*$/.test(id) ? Number(id) : id;
  assert(positive(releaseId) && info?.id === releaseId, 'Public release ID mismatch');
  assert(info.draft === false && info.prerelease === true && info.tag_name === tag, 'Expected the public JBots preview tag');
  const { files } = validateRecord(record);
  assert(Array.isArray(info.assets) && info.assets.length === files.size, 'Unexpected public asset count');
  for (const { name, state, digest, size, browser_download_url: url } of info.assets) {
    const expected = files.get(name);
    assert(expected && state === 'uploaded' && digest === expected.digest && size === expected.size &&
      url === `https://github.com/coo0/Jbots/releases/download/${tag}/${name}`, `Invalid or duplicate public asset: ${name}`);
    files.delete(name);
  }
}
