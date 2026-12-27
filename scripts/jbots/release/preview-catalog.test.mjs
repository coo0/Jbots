import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { join } from 'node:path';
import test from 'node:test';
import { previewSettings, signPreview, takeSecret, verifyPreview } from './preview-catalog.mjs';
import { recheckPublicPreview, verifyCatalog } from './update-catalog.mjs';
import { release } from './version.mjs';

const inputs = { PUBLIC_RELEASE_ID: '42', PREVIEW_SEQUENCE: '7', PREVIEW_ROLLOUT: '15', PREVIEW_PAUSED: 'false' };
const settings = previewSettings(inputs);

test('预览命令拒绝缺失发行号、错误序号和宽松类型转换', () => {
  assert.deepEqual(settings, { id: '42', sequence: 7, rollout: 15, paused: false });
  assert.equal(previewSettings({ ...inputs, PREVIEW_ROLLOUT: '0', PREVIEW_PAUSED: 'true' }).paused, true);
  for (const [name, bad] of Object.entries({
    PUBLIC_RELEASE_ID: ['0', '42?draft=true', '1e2'], PREVIEW_SEQUENCE: ['01', '0', '9007199254740992'],
    PREVIEW_ROLLOUT: ['101', '-1', ' 1', '1.0'], PREVIEW_PAUSED: ['True', '0', '1'],
  })) {
    for (const value of [undefined, '', ...bad]) assert.throws(() => previewSettings({ ...inputs, [name]: value }), new RegExp(name));
  }
});

test('签名凭据从环境取走且错误不回显，独立复验不接受凭据', () => {
  const env = { JBOTS_PREVIEW_SECRET_B64: 'not-a-key' };
  assert.throws(() => takeSecret('sign', env), error => !String(error).includes('not-a-key'));
  assert.deepEqual(env, {});
  assert.throws(() => takeSecret('sign', env), /Missing/);
  assert.equal(takeSecret('verify', env), undefined);
  env.JBOTS_PREVIEW_SECRET_B64 = 'dGVzdA==';
  assert.throws(() => takeSecret('verify', env), /must not receive/);
  assert.deepEqual(env, {});
});

test('仅匿名读取明确指定的公开预览，拒绝草稿、稳定发行与错误状态', async () => {
  const info = { id: 42, tag_name: `jbots-v${release.version}`, prerelease: true, draft: false };
  for (const response of [Response.json({ ...info, draft: true }), Response.json({ ...info, prerelease: false }), new Response('', { status: 404 })]) {
    await assert.rejects(recheckPublicPreview({}, '42', async (url, options) => {
      assert.equal(url, 'https://api.github.com/repos/coo0/Jbots/releases/42');
      assert.equal(options.redirect, 'error');
      assert.equal(options.headers, undefined);
      return response;
    }), /public JBots preview|unavailable/);
  }
  await assert.rejects(recheckPublicPreview({}, undefined, () => assert.fail('unexpected network')), /PUBLIC_RELEASE_ID/);
});

test('隔离演练身份签署的目录仅支持手动安装，独立复验绑定预览参数和包字节', t => {
  if (spawnSync('minisign', ['-v'], { windowsHide: true }).error?.code === 'ENOENT') return t.skip('requires minisign');
  const root = mkdtempSync(join(tmpdir(), 'jbots-ephemeral-test-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const key = join(root, 'test.key');
  const pub = join(root, 'test.pub');
  execFileSync('minisign', ['-G', '-W', '-s', key, '-p', pub], { windowsHide: true, stdio: 'ignore' });
  const publicKey = readFileSync(pub, 'utf8').trim().split(/\r?\n/).at(-1);
  const env = { JBOTS_PREVIEW_SECRET_B64: readFileSync(key, 'base64') };
  rmSync(key);
  const secret = takeSecret('sign', env);
  assert.deepEqual(env, {});
  const name = 'JBots-test.AppImage';
  mkdirSync(join(root, 'jbots-release'));
  const file = join(root, 'jbots-release', name);
  writeFileSync(file, 'stub');
  const record = { release, files: [{ name, platform: 'linux-x64', version: release.desktop, signing: 'not-certified',
    size: 4, sha256: createHash('sha256').update('stub').digest('hex') }] };
  const wrongKey = Buffer.from(publicKey, 'base64');
  wrongKey[2] ^= 1;
  const malformed = Buffer.from(secret);
  assert.throws(() => signPreview(root, record, settings, malformed, wrongKey.toString('base64')), /Minisign .* failed/);
  assert(malformed.every(byte => byte === 0));
  const catalog = signPreview(root, record, { ...settings, interactive: [name] }, secret, publicKey);
  assert(secret.every(byte => byte === 0));
  assert.equal(verifyCatalog(root, record, catalog, publicKey).assets[0].mode, 'manual');
  verifyPreview(root, record, settings, catalog, publicKey);
  for (const changed of [{ sequence: 8 }, { rollout: 16 }, { paused: true }]) {
    assert.throws(() => verifyPreview(root, record, { ...settings, ...changed }, catalog, publicKey), /mismatch/);
  }
  writeFileSync(file, 'fake');
  assert.throws(() => verifyPreview(root, record, settings, catalog, publicKey), /verification/);
});

test('候选签名自动创建输出目录，输入缺失时不生成目录文件', t => {
  const root = mkdtempSync(join(tmpdir(), 'jbots-stage-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const out = join(root, 'output');
  const result = spawnSync(process.execPath, [fileURLToPath(new URL('./preview-catalog.mjs', import.meta.url)),
    'sign-candidate', join(root, 'missing-input'), out], {
    env: { ...inputs, JBOTS_PREVIEW_SECRET_B64: 'dGVzdA==' }, windowsHide: true, encoding: 'utf8',
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /missing-input/);
  assert.deepEqual(readdirSync(out), []);
});
