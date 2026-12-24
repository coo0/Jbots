import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseJsonc } from '../../product-customization/resolver.mjs';

// Called only for JBots; upstream builds never need to load the release files.
export function readRelease(root) {
  const read = name => readFileSync(join(root, 'products/jbots', name), 'utf8');
  const config = parseJsonc(read('release.jsonc'), 'release.jsonc');
  const fields = ['version', 'desktop', 'android', 'fnos'];
  const semver = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
  if (!config || fields.some(key => typeof config[key] !== 'string' || !semver.test(config[key])) ||
      config.channel !== 'preview' || !Number.isInteger(config.build) || config.build < 16 || config.build > 2100000000 ||
      typeof config.notes !== 'string' || !config.notes.trim() || Object.keys(config).length !== fields.length + 3) {
    throw new Error('Invalid JBots release.jsonc: expected preview, version, desktop, android, build, fnos and notes');
  }
  const mobile = JSON.parse(read('mobile/android.json'));
  if (mobile.id !== 'com.jbots.mobile' || mobile.version !== config.android || mobile.build !== config.build) {
    throw new Error('JBots release.jsonc does not match mobile/android.json');
  }
  const manifest = read('fnos/manifest').split(/\r?\n/);
  for (const [key, value] of Object.entries({ appname: 'jbots-relay', platform: 'x86', version: config.fnos })) {
    const lines = manifest.filter(line => line.startsWith(`${key}=`));
    if (lines.length !== 1 || lines[0] !== `${key}=${value}`) {
      throw new Error(`JBots release.jsonc does not match fnos/manifest: ${key}`);
    }
  }
  return Object.freeze(config);
}
