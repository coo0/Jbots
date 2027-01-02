import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseJsonc } from '../../product-customization/resolver.mjs';

// Called only for JBots; upstream builds never need to load the release files.
export function readRelease(root) {
  const read = name => readFileSync(join(root, 'products/jbots', name), 'utf8');
  const config = parseJsonc(read('release.jsonc'), 'release.jsonc');
  const version = config?.version;
  if (typeof version !== 'string' || !/^[1-9]\d*\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})$/.test(version) ||
      config.channel !== 'preview' || typeof config.notes !== 'string' || !config.notes.trim() || Object.keys(config).length !== 3) {
    throw new Error('Invalid JBots release.jsonc: expected preview, version and notes');
  }
  // Android 2.0.9 was reissued as build 26. Reserve that extra revision going forward.
  const [major, minor, patch] = version.split('.').map(Number);
  const revision = (major - 2) * 1000000 + minor * 1000 + patch;
  const build = revision + (revision >= 9 ? 17 : 16);
  if (build < 17 || build > 2100000000) throw new Error('Invalid JBots release.jsonc: Android build out of range');
  const mobile = JSON.parse(read('mobile/android.json'));
  if (mobile.id !== 'com.jbots.mobile' || 'version' in mobile || 'build' in mobile) {
    throw new Error('JBots release.jsonc does not match mobile/android.json');
  }
  const manifest = read('fnos/manifest').split(/\r?\n/);
  for (const [key, value] of Object.entries({ appname: 'jbots-relay', platform: 'x86', version: '@JBOTS_VERSION@' })) {
    const lines = manifest.filter(line => line.startsWith(`${key}=`));
    if (lines.length !== 1 || lines[0] !== `${key}=${value}`) {
      throw new Error(`JBots release.jsonc does not match fnos/manifest: ${key}`);
    }
  }
  return Object.freeze({ ...config, desktop: version, android: version, build, fnos: version });
}
