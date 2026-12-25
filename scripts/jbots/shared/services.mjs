import { lstatSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseJsonc } from '../../product-customization/resolver.mjs';

const previewUrl = 'https://raw.githubusercontent.com/coo0/Jbots/jbots-updates/v1/preview.json';

// A 42-byte Minisign public key encodes to exactly 56 Base64 characters without padding.
function validPublicKey(value) {
  return typeof value === 'string' && /^[A-Za-z0-9+/]{56}$/.test(value) &&
    Buffer.from(value, 'base64').toString('latin1', 0, 2) === 'Ed';
}

export function readPreviewPublicKey(root) {
  const file = join(root, 'products/jbots/preview.pub');
  const info = lstatSync(file, { throwIfNoEntry: false });
  if (!info?.isFile() || info.size < 56 || info.size > 58) {
    throw new Error('JBots preview.pub: 缺少有效的预览更新公钥文件');
  }
  const key = readFileSync(file, 'utf8').replace(/\r?\n$/, '');
  if (!validPublicKey(key)) throw new Error('JBots preview.pub: 必须是单行 Base64 Minisign 公钥');
  return key;
}

const groups = {
  services: ['account', 'directory', 'relay', 'market', 'skills', 'atlas'],
  links: ['home', 'help', 'feedback', 'repo', 'releases', 'license', 'phone'],
};

function fields(value, keys, name) {
  if (!value || typeof value !== 'object' || Array.isArray(value) ||
      Object.keys(value).some(key => !keys.includes(key))) {
    throw new Error(`JBots ${name}: 配置结构或字段名错误`);
  }
}

function endpoint(value = '', name) {
  if (value === '') return '';
  const url = typeof value === 'string' && URL.canParse(value) && new URL(value);
  if (!url || !value.startsWith('https://') || /[\s\\?#]/.test(value) || url.username || url.password) {
    throw new Error(`JBots ${name}: 仅支持不含凭据、查询参数及片段的公开 HTTPS 地址`);
  }
  return url.href;
}

export function serviceEnvironment(config) {
  const env = { JBOTS_SERVICES: '1' };
  for (const [group, keys] of Object.entries(groups)) {
    const values = config[group];
    fields(values, keys, group);
    for (const key of keys) {
      env[`JBOTS_${key.toUpperCase()}_URL`] = endpoint(values[key], `${group}.${key}`);
    }
  }
  fields(config.updates, ['desktop', 'cli', 'catalog'], 'updates');
  for (const member of ['desktop', 'cli']) {
    const channel = config.updates[member] ?? {};
    fields(channel, ['url', 'fallback', 'pubkey'], member);
    const { pubkey = '' } = channel;
    const url = endpoint(channel.url, `${member}.url`);
    const fallback = endpoint(channel.fallback, `${member}.fallback`);
    if (typeof pubkey !== 'string' || /[\r\n\0]|PRIVATE KEY/i.test(pubkey) || pubkey !== pubkey.trim() ||
        Boolean(url) !== Boolean(pubkey) || (fallback && !url)) {
      throw new Error(`JBots ${member}: 必须同时配置更新主地址与单行验签公钥`);
    }
    const prefix = member === 'desktop' ? 'JBOTS_UPDATE' : 'JBOTS_CLI_UPDATE';
    env[`${prefix}_URL`] = url;
    env[`${prefix}_FALLBACK`] = fallback;
    env[`${prefix}_PUBKEY`] = pubkey;
  }
  const catalog = config.updates.catalog ?? {};
  fields(catalog, ['url', 'fallback', 'pubkey'], 'catalog');
  const { url = '', fallback = '', pubkey = '' } = catalog;
  if (url !== '' && url !== previewUrl) {
    throw new Error('JBots catalog.url: 仅支持已批准的 preview 目录地址');
  }
  if (fallback !== '') {
    throw new Error('JBots catalog.fallback: 暂不支持备源');
  }
  if (Boolean(url) !== Boolean(pubkey) || (pubkey !== '' && !validPublicKey(pubkey))) {
    throw new Error('JBots catalog.pubkey: 必须与主地址同时配置，且为单行 Base64 Minisign 公钥');
  }
  if (url && env.JBOTS_UPDATE_URL) {
    throw new Error('JBots updates: catalog 与旧 desktop 更新配置不能同时启用');
  }
  env.JBOTS_CATALOG_URL = url;
  env.JBOTS_CATALOG_FALLBACK = fallback;
  env.JBOTS_CATALOG_PUBKEY = pubkey;
  return env;
}

export function readServiceEnvironment(root) {
  const config = {};
  for (const name of [...Object.keys(groups), 'updates']) {
    const file = join(root, 'products/jbots', `${name}.jsonc`);
    config[name] = parseJsonc(readFileSync(file, 'utf8'), file);
  }
  const env = serviceEnvironment(config);
  const preview = process.env.JBOTS_PREVIEW_BUILD;
  if (preview === undefined || preview === '0') return env;
  if (preview !== '1') throw new Error('JBOTS_PREVIEW_BUILD: 仅允许 0 或 1');
  if (env.JBOTS_CATALOG_URL || env.JBOTS_UPDATE_URL) {
    throw new Error('JBots 预览构建不能同时配置 catalog 或旧 desktop 更新渠道');
  }
  env.JBOTS_CATALOG_URL = previewUrl;
  env.JBOTS_CATALOG_PUBKEY = readPreviewPublicKey(root);
  return env;
}

export function readCatalogEnvironment(root) {
  const { JBOTS_CATALOG_URL, JBOTS_CATALOG_PUBKEY } = readServiceEnvironment(root);
  return { JBOTS_CATALOG_URL, JBOTS_CATALOG_PUBKEY };
}
