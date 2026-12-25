import assert from 'node:assert/strict';
import test from 'node:test';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readCatalogEnvironment, readServiceEnvironment, serviceEnvironment } from './services.mjs';

const url = 'https://raw.githubusercontent.com/coo0/Jbots/jbots-updates/v1/preview.json';
// Synthetic data for format checks only; not a trusted signing key.
const pubkey = Buffer.concat([Buffer.from('Ed'), Buffer.alloc(40, 0xff)]).toString('base64');
const catalog = { url, pubkey };
const legacy = { url: 'https://updates.example/latest.json', fallback: 'https://backup.example/latest.json', pubkey: 'fixture' };
const environment = updates => serviceEnvironment({ services: {}, links: {}, updates });

test('preview builds require explicit opt-in and trust only the product public key', t => {
  const root = mkdtempSync(join(tmpdir(), 'jbots-preview-'));
  const previous = process.env.JBOTS_PREVIEW_BUILD;
  t.after(() => {
    if (previous === undefined) delete process.env.JBOTS_PREVIEW_BUILD;
    else process.env.JBOTS_PREVIEW_BUILD = previous;
    rmSync(root, { recursive: true, force: true });
  });
  const product = join(root, 'products/jbots');
  mkdirSync(product, { recursive: true });
  for (const name of ['services', 'links', 'updates']) writeFileSync(join(product, `${name}.jsonc`), '{}');
  const key = join(product, 'preview.pub');
  const read = () => readCatalogEnvironment(root);
  const disabled = { JBOTS_CATALOG_URL: '', JBOTS_CATALOG_PUBKEY: '' };
  delete process.env.JBOTS_PREVIEW_BUILD;
  assert.deepEqual(read(), disabled);
  for (const value of ['', 'true', ' 1', '2']) {
    process.env.JBOTS_PREVIEW_BUILD = value;
    assert.throws(read, /JBOTS_PREVIEW_BUILD/);
  }
  process.env.JBOTS_PREVIEW_BUILD = '1';
  assert.throws(read, /preview\.pub/);
  for (const value of ['', ` ${pubkey}`, `${pubkey}\n\n`, `${pubkey}\n${pubkey}`, `XX${pubkey.slice(2)}`]) {
    writeFileSync(key, value);
    assert.throws(read, /preview\.pub/);
  }
  for (const ending of ['', '\n', '\r\n']) {
    writeFileSync(key, pubkey + ending);
    assert.deepEqual(read(), { JBOTS_CATALOG_URL: url, JBOTS_CATALOG_PUBKEY: pubkey });
    assert.deepEqual(readServiceEnvironment(root), environment({ catalog }));
  }
  process.env.JBOTS_PREVIEW_BUILD = '0';
  assert.deepEqual(read(), disabled);
  process.env.JBOTS_PREVIEW_BUILD = '1';
  for (const updates of [{ desktop: legacy }, { catalog }]) {
    writeFileSync(join(product, 'updates.jsonc'), JSON.stringify(updates));
    assert.throws(read, /不能同时配置/);
  }
});

test('catalog is optional and defaults to disabled without changing legacy output', () => {
  for (const config of [{}, { catalog: {} }, { catalog: { url: '', fallback: '', pubkey: '' } }]) {
    const env = environment({ ...config, desktop: legacy, cli: legacy });
    for (const [field, value] of Object.entries(legacy)) {
      assert.equal(env[`JBOTS_UPDATE_${field.toUpperCase()}`], value);
      assert.equal(env[`JBOTS_CLI_UPDATE_${field.toUpperCase()}`], value);
      assert.equal(env[`JBOTS_CATALOG_${field.toUpperCase()}`], '');
    }
  }
});

test('catalog projects independently without enabling desktop or CLI updates', () => {
  const env = environment({ catalog });
  assert.deepEqual([env.JBOTS_CATALOG_URL, env.JBOTS_CATALOG_FALLBACK, env.JBOTS_CATALOG_PUBKEY], [url, '', pubkey]);
  for (const prefix of ['JBOTS_UPDATE', 'JBOTS_CLI_UPDATE']) {
    for (const field of ['URL', 'FALLBACK', 'PUBKEY']) {
      assert.equal(env[`${prefix}_${field}`], '');
    }
  }
  assert.equal(environment({ catalog, cli: legacy }).JBOTS_CLI_UPDATE_URL, legacy.url);
  assert.throws(() => environment({ catalog, desktop: legacy }), /不能同时启用/);
});

test('catalog rejects unapproved addresses, fallback and unknown fields', () => {
  for (const candidate of [url.replace('https:', 'http:'), url.replace('preview', 'stable'),
    url.replace('coo0', 'COO0'), url.replace('/v1/', '/v1/./'), `${url}?`, `${url}#`, null]) {
    assert.throws(() => environment({ catalog: { ...catalog, url: candidate } }), /catalog\.url/);
  }
  for (const fallback of [url, legacy.fallback, null]) {
    assert.throws(() => environment({ catalog: { ...catalog, fallback } }), /catalog\.fallback/);
  }
  assert.throws(() => environment({ catalog: { ...catalog, extra: '' } }), /catalog: 配置结构或字段名错误/);
  assert.throws(() => environment({ catalog: [] }), /catalog: 配置结构或字段名错误/);
  assert.throws(() => environment({ catalogs: {} }), /updates: 配置结构或字段名错误/);
});

test('catalog requires a paired URL and strict single-line Minisign public key', () => {
  assert.throws(() => environment({ catalog: { pubkey } }), /catalog\.pubkey/);
  for (const candidate of ['', null, 'fixture', `${pubkey}\n`, `${pubkey.slice(0, 8)}\n${pubkey.slice(8)}`,
    ` ${pubkey}`, `${pubkey}=`, pubkey.replaceAll('/', '_'),
    Buffer.from(`Ed${'x'.repeat(39)}`).toString('base64'),
    Buffer.from(`ED${'x'.repeat(40)}`).toString('base64')]) {
    assert.throws(() => environment({ catalog: { url, pubkey: candidate } }), /catalog\.pubkey/);
  }
});
