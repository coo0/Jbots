import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { parse } from 'yaml';
import { checkRelease, due, renew } from './renew-preview.mjs';

const day = 86400;
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const targets = [['linux-x64', 'appimage'], ['windows-x64', 'exe'], ['windows-x64', 'zip'],
  ['macos-arm64', 'dmg'], ['macos-x64', 'dmg'], ['android', 'apk'], ['fnos', 'fpk']];
const data = { version: '2.0.17', tag: 'jbots-v2.0.17', issuedAt: day, expiresAt: 31 * day,
  sequence: 41, paused: true, rollout: 20, assets: targets.map(([platform, kind], i) => ({
    platform, kind, build: platform === 'android' ? 17 : 0,
    name: `test-${i}`, size: 1, sha256: hash(String(i)), mode: 'manual', version: '2.0.1', signature: 'unchanged',
  })) };
const interactive = { ...data, assets: data.assets.map((a, i) => ({ ...a, mode: i < 5 ? 'interactive' : 'manual' })) };

test('续签边界、过期恢复和暂停灰度保持不变', () => {
  assert.equal(due(data, 21 * day), false);
  assert.throws(() => renew(data, 21 * day));
  for (const original of [data, interactive]) {
    for (const time of [21 * day + 1, 32 * day]) {
      assert.deepEqual(renew(original, time), { ...original, sequence: 42, issuedAt: time, expiresAt: time + 30 * day });
    }
  }
  assert.throws(() => renew({ ...data, sequence: Number.MAX_SAFE_INTEGER }, 32 * day));
  for (const platform of ['android', 'fnos']) {
    const assets = interactive.assets.map(a => a.platform === platform ? { ...a, mode: 'interactive' } : a);
    assert.throws(() => renew({ ...interactive, assets }, 32 * day), /Unsupported preview package mode/);
  }
});

test('按已签旧版而非工作树版本复验七包，拒绝缺包、错误摘要、篡改内容、错误校验表和草稿', async () => {
  const prefix = `https://github.com/coo0/Jbots/releases/download/${data.tag}/`;
  const sums = data.assets.map(a => `${a.sha256}  ${a.name}\n`).join('');
  for (const fault of ['', 'missing', 'digest', 'bytes', 'sums', 'draft', 'redirect']) {
    const files = new Map(data.assets.map((a, i) => [a.name, String(i)]));
    files.set('SHA256SUMS', fault === 'sums' ? 'bad' : sums);
    const assets = [...files].map(([name, body]) => ({ name, digest: `sha256:${hash(body)}`, size: body.length,
      state: 'uploaded', browser_download_url: prefix + name }));
    if (fault === 'missing') assets.pop();
    if (fault === 'digest') assets[0].digest = assets[1].digest;
    if (fault === 'bytes') files.set('test-0', 'z');
    const result = checkRelease(data, async url => {
      if (url === `https://api.github.com/repos/coo0/Jbots/releases/tags/${data.tag}`) {
        return Response.json({ tag_name: data.tag, draft: fault === 'draft', prerelease: true, assets });
      }
      if (fault === 'redirect') return Response.redirect('https://example.org/');
      assert(url.startsWith(prefix));
      return new Response(files.get(url.slice(prefix.length)));
    });
    if (fault) await assert.rejects(result);
    else await result;
  }
});

test('只有默认分支调度，签名和写入权限隔离，不构建产品', () => {
  const workflow = parse(readFileSync(new URL('../../../.github/workflows/jbots-renew.yml', import.meta.url), 'utf8'));
  const { dispatch, check, sign, publish } = workflow.jobs;
  assert.equal(workflow.on.schedule[0].cron, '17 3 * * 1');
  assert.match(dispatch.if, /refs\/heads\/main/);
  assert.match(dispatch.steps[0].run, /--ref develop/);
  assert.match(check.if, /refs\/heads\/develop/);
  assert.equal(check.steps.at(-1).with.path.trim(), 'original.json\noriginal-desktop.json');
  assert.equal(sign.if, "needs.check.outputs.due == 'true'");
  assert.equal(sign.environment, 'jbots-preview-signing');
  assert.equal(publish.environment, 'jbots-preview-channel');
  assert.equal(publish.concurrency, 'jbots-preview-channel');
  assert.equal(publish.permissions.contents, 'write');
  assert.match(publish.steps.at(-2).run, /renew-preview.mjs verify/);
  assert.doesNotMatch(JSON.stringify([check, publish]), /secrets\.|cargo build|package-fnos/);
});

test('临时密钥完整续签，原始包签名不变，错误签名拒绝', async t => {
  const { execFileSync } = await import('node:child_process');
  const { mkdtempSync, rmSync, mkdirSync } = await import('node:fs');
  const { tmpdir } = await import('node:os');
  const { signPayload } = await import('./update-catalog.mjs');
  const { verified, validateTransition } = await import('./preview-channel.mjs');
  const root = mkdtempSync(`${tmpdir()}/jbots-renew-test-`);
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const secret = `${root}/secret`;
  execFileSync('minisign', ['-G', '-W', '-s', secret, '-p', `${root}/pub`], { windowsHide: true, stdio: 'ignore' });
  const key = readFileSync(`${root}/pub`, 'utf8').trim().split('\n').at(-1);
  const original = signPayload({ ...interactive, schemaVersion: 1, product: 'jbots', channel: 'preview' }, root, secret, key);
  const old = verified(original, key);
  mkdirSync(`${root}/next`);
  const renewed = signPayload(renew(old), `${root}/next`, secret, key);
  const result = validateTransition(renewed, key, original);
  assert.deepEqual(result, renew(old, result.issuedAt));
  assert.throws(() => verified(JSON.stringify({ ...JSON.parse(renewed), signature: JSON.parse(original).signature }), key));
});
