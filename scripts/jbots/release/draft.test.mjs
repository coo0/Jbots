import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { checksums, installers } from './collect.mjs';
import { packages, writeDraft } from './draft.mjs';

async function fixture(t) {
  const cwd = mkdtempSync(join(tmpdir(), 'jbots draft '));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const dir = join(cwd, 'jbots-release');
  mkdirSync(dir);
  for (const name of packages) writeFileSync(join(dir, name), `fixture:${name}`);
  const sum = async () => writeFileSync(join(dir, 'SHA256SUMS'), await checksums(dir, packages));
  await sum();
  writeFileSync(join(cwd, 'release-notes.md'), '## Test release\n');
  const env = { GITHUB_REPOSITORY: 'coo0/Jbots', GITHUB_SHA: 'a'.repeat(40), GH_TOKEN: 'mock' };
  let nextId = 10;
  const mock = { writes: [], env, dir, sum };
  const response = (data, status = 200) => ({ ok: status < 300, status, json: () => structuredClone(data) });
  async function request(url, options) {
    const { hostname, pathname, searchParams } = new URL(url);
    assert.equal(hostname, options.duplex ? 'uploads.github.com' : 'api.github.com');
    const path = pathname.replace(/^\/repos\/coo0\/Jbots\//, '');
    const { method } = options;
    if (method !== 'GET') mock.writes.push(`${method} ${path}`);
    if (path.startsWith('git/ref/tags/')) return mock.tag ? response({}) : response(null, 404);
    if (path === 'releases') {
      if (method === 'GET') return response(mock.record ? [mock.record] : []);
      assert(!mock.record && method === 'POST');
      mock.record = { ...JSON.parse(options.body), id: nextId++, assets: [] };
      assert(mock.record.draft && mock.record.prerelease);
      return response(mock.record, 201);
    }
    const record = mock.record;
    if (path === `releases/${record.id}`) {
      if (method === 'GET') return response(record);
      assert.equal(method, 'PATCH');
      if (mock.failMetadata) return response(null, 500);
      Object.assign(record, JSON.parse(options.body));
      assert(record.prerelease);
      if (!record.draft) {
        assert.equal(record.assets.length, 10);
        assert.equal(record.make_latest, 'false');
      }
      return response(record);
    }
    if (path === `releases/${record.id}/assets`) {
      const name = searchParams.get('name');
      const label = searchParams.get('label');
      assert(!record.assets.some(asset => asset.name === name));
      const hash = createHash('sha256');
      for await (const chunk of options.body) hash.update(chunk);
      const digest = mock.corrupt ? 'bad' : `sha256:${hash.digest('hex')}`;
      const asset = { name, label, digest, id: nextId++, state: 'uploaded' };
      record.assets.push(asset);
      return response(asset, 201);
    }
    const asset = record.assets.find(item => path === `releases/assets/${item.id}`);
    assert(asset, `Unknown mocked asset endpoint ${path}`);
    if (method === 'DELETE') {
      if (mock.failDelete === asset.name) {
        delete mock.failDelete;
        return response(null, 503);
      }
      record.assets = record.assets.filter(item => item.id !== asset.id);
      return response(null, 204);
    }
    const update = JSON.parse(options.body);
    assert(!record.assets.some(other => other.name === update.name));
    if (mock.failRename === update.name) {
      delete mock.failRename;
      return response(null, 502);
    }
    Object.assign(asset, update);
    return response(asset);
  }
  mock.run = () => writeDraft({ cwd, env, request, preflight: mock.preflight });
  mock.update = async () => {
    writeFileSync(join(dir, packages[0]), 'new binary');
    await sum();
    env.DRAFT_ID = String(mock.record.id);
  };
  mock.live = () => mock.record.assets.filter(asset => !/^(staged|previous)-/.test(asset.name));
  return mock;
}

test('创建十附件草稿并回读，完全相同的重试零写入', async t => {
  const mock = await fixture(t);
  assert.equal(await mock.run(), 10);
  assert.equal(mock.record.assets.length, 10);
  assert.equal(mock.live().length, 10);
  mock.writes.length = 0;
  assert.equal(await mock.run(), 10);
  assert.deepEqual(mock.writes, []);
});

test('缺包、错误摘要、跨仓库和已存在的标签不允许写入', async t => {
  const mock = await fixture(t);
  mock.tag = true;
  await assert.rejects(mock.run(), /Tag already exists/);
  writeFileSync(join(mock.dir, 'SHA256SUMS'), 'bad');
  await assert.rejects(mock.run(), /Checksum mismatch/);
  rmSync(join(mock.dir, packages[0]));
  await assert.rejects(mock.run(), /Unexpected release files/);
  mock.env.GITHUB_REPOSITORY = 'other/repo';
  await assert.rejects(mock.run(), /other\/repo/);
  assert.deepEqual(mock.writes, []);
});

test('更新必须指定正确草稿，拒绝已发布版本、非托管草稿和陌生资产', async t => {
  const mock = await fixture(t);
  await mock.run();
  await mock.update();
  mock.writes.length = 0;
  delete mock.env.DRAFT_ID;
  await assert.rejects(mock.run(), /specify DRAFT_ID/);
  mock.env.DRAFT_ID = '99';
  await assert.rejects(mock.run(), /Draft ID must match/);
  mock.env.DRAFT_ID = '10';
  mock.record.draft = false;
  await assert.rejects(mock.run(), /unpublished/);
  mock.record.draft = true;
  const body = mock.record.body;
  mock.record.body = 'unmanaged';
  await assert.rejects(mock.run(), /unpublished/);
  mock.record.body = body;
  mock.record.assets.push({ id: 999, name: 'extra.zip' });
  await assert.rejects(mock.run(), /Unknown draft asset/);
  assert.deepEqual(mock.writes, []);
});

// Seed a previous build without mutating the frozen release configuration.
async function previousBuild(t) {
  const mock = await fixture(t);
  await mock.run();
  const apk = mock.live().find(a => a.name.endsWith('.apk'));
  const old = apk.name.replace(/-(\d+)-android-/, (_, n) => `-${Number(n) - 1}-android-`);
  apk.name = apk.label = old;
  apk.digest = `sha256:${'b'.repeat(64)}`;
  const sums = mock.live().filter(a => a.name !== 'SHA256SUMS')
    .sort((a, b) => a.name < b.name ? -1 : 1).map(a => `${a.digest.slice(7)}  ${a.name}\n`).join('');
  const hash = createHash('sha256').update(sums).digest('hex');
  mock.record.body = mock.record.body.replace(/[a-f0-9]{64}/, hash);
  mock.live().find(a => a.name === 'SHA256SUMS').digest = `sha256:${hash}`;
  mock.env.DRAFT_ID = String(mock.record.id);
  mock.writes.length = 0;
  return { mock, old };
}

test('同一发行号升级安卓构建：恢复旧文件名、重试后仅保留新版与新摘要', async t => {
  const { mock, old } = await previousBuild(t);
  const before = structuredClone(mock.live());
  mock.failMetadata = true;
  await assert.rejects(mock.run(), /failed: 500/);
  assert.deepEqual(mock.live(), before);
  delete mock.failMetadata;
  mock.failDelete = `previous-${old}`;
  await assert.rejects(mock.run(), /failed: 503/);
  await mock.run();
  assert.deepEqual(mock.record.assets.map(a => a.name).sort(), [...packages, 'SHA256SUMS'].sort());
  assert(!mock.record.body.includes('jbots-backups'));
});

test('经旧指纹验证的七包草稿可迁移；元数据失败时仍保留原八附件', async t => {
  const mock = await fixture(t);
  await mock.run();
  mock.record.assets = mock.record.assets.filter(a => !a.name.endsWith('.app.tar.gz'));
  const fingerprint = createHash('sha256').update(await checksums(mock.dir, installers)).digest('hex');
  mock.record.body = mock.record.body.replace(/[a-f0-9]{64}/, fingerprint);
  mock.record.assets.find(a => a.name === 'SHA256SUMS').digest = `sha256:${fingerprint}`;
  const before = structuredClone(mock.live());
  assert.equal(before.length, 8);
  mock.env.DRAFT_ID = String(mock.record.id);
  mock.failMetadata = true;
  await assert.rejects(mock.run(), /failed: 500/);
  assert.deepEqual(mock.live(), before);
  delete mock.failMetadata;
  await mock.run();
  assert.deepEqual(mock.record.assets.map(a => a.name).sort(), [...packages, 'SHA256SUMS'].sort());
});

test('旧包摘要或旧清单被替换时禁止任何写入', async t => {
  const { mock, old } = await previousBuild(t);
  for (const name of [old, 'SHA256SUMS']) {
    const asset = mock.live().find(a => a.name === name);
    const digest = asset.digest;
    asset.digest = `sha256:${'f'.repeat(64)}`;
    await assert.rejects(mock.run(), /Old draft fingerprint mismatch/);
    asset.digest = digest;
  }
  mock.record.assets.push({ ...mock.live().find(a => a.name === old), id: 999, name: `staged-${old}` });
  await assert.rejects(mock.run(), /Unknown draft asset/);
  assert.deepEqual(mock.writes, []);
});

for (const kind of ['corrupt', 'failRename', 'failMetadata']) {
  test(`草稿失败不破坏上一套包，再次执行可收敛：${kind}`, async t => {
    const mock = await fixture(t);
    await mock.run();
    const old = structuredClone(mock.live());
    await mock.update();
    mock[kind] = kind === 'failRename' ? 'SHA256SUMS' : true;
    await assert.rejects(mock.run(), /Bad staging digest|failed: 50/);
    assert.deepEqual(mock.live(), old);
    delete mock[kind];
    assert.equal(await mock.run(), 10);
    assert.equal(mock.record.assets.length, 10);
    assert.equal(mock.live().length, 10);
    assert(!mock.live().some(asset => asset.id === old[0].id));
  });
}


test('Build All publishes only verified previews on develop', async t => {
  const mock = await fixture(t);
  Object.assign(mock.env, { PUBLISH_PREVIEW: 'true', GITHUB_WORKFLOW: 'JBots Build All', GITHUB_REF: 'refs/heads/main' });
  await assert.rejects(mock.run());
  assert.equal(mock.writes.length, 0);
  mock.env.GITHUB_REF = 'refs/heads/develop';
  await assert.rejects(mock.run(), /Missing verified preview catalog/);
  assert.deepEqual(mock.writes, []);
  mock.preflight = () => { throw new Error('Invalid signature'); };
  await assert.rejects(mock.run(), /Invalid signature/);
  assert.deepEqual(mock.writes, []);
  let checks = 0;
  mock.preflight = () => () => {
    if (++checks === 2) throw new Error('Preview sequence must increase');
  };
  await assert.rejects(mock.run(), /sequence must increase/);
  assert.equal(mock.record.draft, true);
  assert.equal(mock.record.assets.length, 10);
  await mock.run();
  assert.equal(checks, 4);
  assert.equal(mock.record.draft, false);
  assert.equal(mock.record.prerelease, true);
});

test('corrupt uploads never become public', async t => {
  const mock = await fixture(t);
  Object.assign(mock.env, { PUBLISH_PREVIEW: 'true', GITHUB_WORKFLOW: 'JBots Build All', GITHUB_REF: 'refs/heads/develop' });
  mock.preflight = () => () => {};
  mock.corrupt = true;
  await assert.rejects(mock.run(), /Bad staging digest/);
  assert.equal(mock.record.draft, true);
});

test('真实发布入口可加载预检模块，缺失签名目录时在联网前明确失败', () => {
  const file = fileURLToPath(new URL('./draft.mjs', import.meta.url));
  const result = spawnSync(process.execPath, [file], {
    windowsHide: true, encoding: 'utf8', timeout: 10000,
    env: { GITHUB_REPOSITORY: 'coo0/Jbots', GITHUB_SHA: 'a'.repeat(40), GH_TOKEN: 'fixture',
      GITHUB_REF: 'refs/heads/develop', GITHUB_WORKFLOW: 'JBots Build All', PUBLISH_PREVIEW: 'true' },
  });
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stderr, /Expected a signed preview catalog/);
});
