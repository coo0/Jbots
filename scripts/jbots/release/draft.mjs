import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { createReadStream, lstatSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checksums, installers, manifest, packages } from './collect.mjs';
import { release } from './version.mjs';

const repo = 'coo0/Jbots';
const tag = `jbots-v${release.version}`;
const marker = '<!-- jbots-unified-v1:';
export { packages };

export async function writeDraft({ cwd = process.cwd(), env = process.env, request = fetch, preflight } = {}) {
  const { GITHUB_REPOSITORY, GITHUB_SHA, GH_TOKEN, DRAFT_ID = '' } = env;
  assert.equal(GITHUB_REPOSITORY, repo);
  assert.equal(release.channel, 'preview');
  assert(GH_TOKEN && /^[a-f0-9]{40}$/.test(GITHUB_SHA), 'Missing token or invalid commit');
  assert(!DRAFT_ID || (/^[1-9]\d*$/.test(DRAFT_ID) && Number.isSafeInteger(Number(DRAFT_ID))), 'Invalid DRAFT_ID');
  const publish = env.PUBLISH_PREVIEW === 'true';
  let checkTransition;
  if (publish) {
    assert.equal(env.GITHUB_REF, 'refs/heads/develop');
    assert.equal(env.GITHUB_WORKFLOW, 'JBots Build All');
    assert(!DRAFT_ID, 'Cannot replace an existing draft during automatic publication');
    assert(preflight, 'Missing verified preview catalog');
    checkTransition = await preflight();
  }
  const dir = join(cwd, 'jbots-release');
  const names = [...packages, manifest];
  assert(lstatSync(dir).isDirectory());
  assert.deepEqual(readdirSync(dir).sort(), [...names].sort(), 'Unexpected release files');
  const notes = join(cwd, 'release-notes.md');
  assert(lstatSync(notes).isFile() && lstatSync(join(dir, manifest)).isFile());
  const body = readFileSync(notes, 'utf8').trim();
  assert(body, 'Empty release notes');
  const sums = await checksums(dir, packages);
  assert.equal(readFileSync(join(dir, manifest), 'utf8'), sums, 'Checksum mismatch');
  const fingerprint = createHash('sha256').update(sums).digest('hex');
  const want = new Map(sums.trimEnd().split('\n').map(line => [line.slice(66), `sha256:${line.slice(0, 64)}`]));
  want.set(manifest, `sha256:${fingerprint}`);
  const metadata = {
    name: `JBots ${release.version} Preview · Desktop ${release.desktop} · Android ${release.android} (${release.build}) · Server ${release.fnos}`,
    body: `${marker}${fingerprint} -->\n\n${body}`,
    draft: true, prerelease: true, target_commitish: GITHUB_SHA,
  };
  const journal = `${metadata.body}\n\n<!-- jbots-backups:`;
  const same = r => Object.entries(metadata).every(([key, value]) => r[key] === value ||
    (key === 'body' && r.body.startsWith(journal) && r.body.endsWith(' -->')));
  // Only component versions and the Android build can vary within a package slot.
  const slot = name => name.replace(/\d+\.\d+\.\d+(-\d+(?=-android-))?/, 'VERSION');
  const slots = new Map(names.map(name => [slot(name), name]));

  async function api(path, method = 'GET', data, file) {
    const headers = { Authorization: `Bearer ${GH_TOKEN}`, Accept: 'application/vnd.github+json' };
    const options = { method, headers, redirect: 'error' };
    if (file) {
      headers['Content-Type'] = 'application/octet-stream';
      headers['Content-Length'] = String(lstatSync(file).size);
      options.body = createReadStream(file);
      options.duplex = 'half';
    } else if (data) {
      headers['Content-Type'] = 'application/json';
      options.body = JSON.stringify(data);
    }
    const res = await request(`https://${file ? 'uploads' : 'api'}.github.com/repos/${repo}/${path}`, options);
    if (path.startsWith('git/ref/') && res.status === 404) return null;
    assert(res.ok, `${method} ${path} failed: ${res.status}`);
    if (res.status !== 204) return res.json();
  }

  const checkChannel = () => checkTransition((resource, method, data) => api(`git/${resource}`, method, data));
  if (publish) await checkChannel();
  assert.equal(await api(`git/ref/tags/${tag}`), null, 'Tag already exists');
  const existing = [];
  for (let page = 1; ; page++) {
    const list = await api(`releases?per_page=100&page=${page}`);
    existing.push(...list.filter(r => r.tag_name === tag));
    if (list.length < 100) break;
  }
  assert(existing.length <= 1, 'Ambiguous draft tag');
  if (DRAFT_ID) assert.equal(existing[0]?.id, Number(DRAFT_ID), 'Draft ID must match the current tag');
  const { id } = existing[0] ?? await api('releases', 'POST', { ...metadata, tag_name: tag });
  assert(Number.isSafeInteger(id) && id > 0);
  const path = `releases/${id}`;
  const matches = (asset, name) => want.has(name) && asset?.state === 'uploaded' && asset.digest === want.get(name);
  // On an interrupted swap the old package is either live or under previous-.
  // Rebuild its exact SHA256SUMS from GitHub digests before trusting any old name.
  const original = new Map();
  async function state(initial = false) {
    const r = await api(path);
    assert(r.id === id && r.tag_name === tag && r.draft === true && r.prerelease === true &&
      /^<!-- jbots-unified-v1:[a-f0-9]{64} -->/.test(r.body), 'Not a managed, unpublished preview');
    assert(DRAFT_ID || same(r), `Existing draft differs; specify DRAFT_ID=${id} to update it`);
    const assets = new Map();
    for (const asset of r.assets) {
      const name = asset.name.replace(/^(staged|previous)-/, '');
      assert(slots.has(slot(name)) && asset.label === name && !assets.has(asset.name) && Number.isSafeInteger(asset.id),
        `Unknown draft asset: ${asset.name}`);
      assets.set(asset.name, asset);
    }
    if (initial && r.body.startsWith(journal) && same(r)) {
      // Only a cleanup interrupted after committing the new metadata needs this journal.
      for (const backup of JSON.parse(r.body.slice(journal.length, -4))) original.set(backup.label, backup);
    } else if (initial && !r.body.startsWith(`${marker}${fingerprint} -->`)) {
      // A managed legacy draft may contain just the seven installers. Select the
      // old set by its checksum fingerprint, not by whether new tar files are live.
      const findOld = name => {
        const candidates = r.assets.filter(a => !a.name.startsWith('staged-') && slot(a.label) === slot(name));
        return candidates.find(a => a.name.startsWith('previous-')) ?? candidates[0];
      };
      const checksum = findOld(manifest);
      const previous = [packages, installers].map(set => set.map(findOld)).find(set => {
        if (!set.every(a => a?.state === 'uploaded' && /^sha256:[a-f0-9]{64}$/.test(a.digest))) return false;
        const oldSums = set.map(a => a.label).sort()
          .map(name => `${set.find(a => a.label === name).digest.slice(7)}  ${name}\n`).join('');
        const digest = createHash('sha256').update(oldSums).digest('hex');
        return r.body.startsWith(`${marker}${digest} -->`) && checksum?.state === 'uploaded' && checksum.digest === `sha256:${digest}`;
      });
      assert(previous, 'Old draft fingerprint mismatch');
      for (const asset of [...previous, checksum]) original.set(asset.label, asset);
    }
    for (const asset of assets.values()) {
      const old = original.get(asset.label);
      assert(original.get(asset.name)?.id === asset.id && asset.name.startsWith('staged-') ||
        (old?.id === asset.id && old.digest === asset.digest && !asset.name.startsWith('staged-')) ||
        (!asset.name.startsWith('previous-') && matches(asset, asset.label)), `Unknown draft asset: ${asset.name}`);
    }
    return { r, assets };
  }
  await state(true);
  async function change(asset, name) {
    assert.equal((await state()).assets.get(asset.name)?.id, asset.id, 'Asset changed concurrently');
    await api(`releases/assets/${asset.id}`, name ? 'PATCH' : 'DELETE', name ? { name, label: asset.label } : undefined);
  }
  async function verify() {
    const snapshot = await state();
    for (const name of names) assert(matches(snapshot.assets.get(name), name), `Bad uploaded asset: ${name}`);
    return snapshot;
  }
  for (const name of names) {
    const { assets } = await state();
    if (matches(assets.get(name), name)) continue;
    const stage = `staged-${name}`;
    const pending = assets.get(stage);
    if (matches(pending, name)) continue;
    const uploaded = await api(`${path}/assets?name=${stage}&label=${name}`, 'POST', undefined, join(dir, name));
    if (!matches(uploaded, name)) {
      // Only the exact failed upload from this request may be discarded.
      assert(uploaded.name === stage && uploaded.label === name && Number.isSafeInteger(uploaded.id));
      original.set(stage, uploaded);
      await change(uploaded);
      throw new Error(`Bad staging digest: ${name}`);
    }
    assert(matches((await state()).assets.get(stage), name), `Bad staging digest: ${name}`);
  }
  const oldNames = new Map([...original.keys()].map(name => [slots.get(slot(name)), name]));
  try {
    for (const name of names) {
      const { assets } = await state();
      if (matches(assets.get(name), name)) continue;
      const current = assets.get(oldNames.get(name));
      const stage = assets.get(`staged-${name}`);
      assert(matches(stage, name), `Missing staged asset: ${name}`);
      if (current) {
        assert(!assets.has(`previous-${current.name}`), 'Unfinished swap; retry the original bundle');
        await change(current, `previous-${current.name}`);
      }
      await change(stage, name);
    }
    const ready = await verify();
    if (!same(ready.r)) {
      const backups = [...ready.assets.values()].filter(a => a.name.startsWith('previous-'))
        .map(({ id, label, digest }) => ({ id, label, digest }));
      const body = backups.length ? `${journal}${JSON.stringify(backups)} -->` : metadata.body;
      await api(path, 'PATCH', { ...metadata, body });
    }
  } catch (error) {
    // A lost response may mean the metadata PATCH succeeded. Keep that complete new set intact.
    const { r, assets } = await state();
    if (!same(r)) {
      for (const name of names) {
        const oldName = oldNames.get(name);
        const previous = assets.get(`previous-${oldName}`);
        if ((previous || !oldName) && matches(assets.get(name), name)) await change(assets.get(name), `staged-${name}`);
        if (previous && !(await state()).assets.has(oldName)) await change(previous, oldName);
      }
    }
    throw error;
  }
  const { r, assets } = await verify();
  assert(same(r), 'Draft metadata mismatch');
  for (const asset of assets.values()) {
    if (want.has(asset.name)) continue;
    assert(same((await verify()).r));
    await change(asset);
  }
  if (r.body !== metadata.body) {
    assert(same((await verify()).r));
    await api(path, 'PATCH', metadata);
  }
  const final = await verify();
  assert(same(final.r) && final.r.body === metadata.body && final.assets.size === names.length, 'Incomplete draft');
  if (publish) {
    assert.equal(await api(`git/ref/tags/${tag}`), null, 'Tag already exists');
    await checkChannel();
    const published = await api(path, 'PATCH', { draft: false, prerelease: true, make_latest: 'false' });
    assert(published.id === id && published.tag_name === tag && published.draft === false &&
      published.prerelease === true, 'Unexpected publication state');
  }
  return id;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { GH_TOKEN } = process.env;
  delete process.env.GH_TOKEN; // Verification tools must not inherit the release-write token.
  const preflight = async () => {
    const { preflightPreview } = await import('./preview-catalog.mjs');
    const { readManifestFile } = await import('./update-catalog.mjs');
    const file = process.argv[2];
    assert(file, 'Expected a signed preview catalog');
    const catalog = readManifestFile(file);
    const desktop = readManifestFile(join(dirname(file), 'desktop.json'));
    return preflightPreview(process.cwd(), catalog, undefined, undefined, undefined, desktop);
  };
  const id = await writeDraft({ preflight, env: { ...process.env, GH_TOKEN } });
  console.log(`Verified JBots preview: ${id}`);
}
