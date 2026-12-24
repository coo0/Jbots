import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseJsonc } from '../../product-customization/resolver.mjs';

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
  fields(config.updates, ['desktop', 'cli'], 'updates');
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
  return env;
}

export function readServiceEnvironment(root) {
  const config = {};
  for (const name of [...Object.keys(groups), 'updates']) {
    const file = join(root, 'products/jbots', `${name}.jsonc`);
    config[name] = parseJsonc(readFileSync(file, 'utf8'), file);
  }
  return serviceEnvironment(config);
}
