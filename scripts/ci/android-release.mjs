import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// Android requires increasing integer codes across beta, preview and stable.
export function androidVersionCode(version) {
  const match = /^([1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-(beta|preview)\.([1-9]\d*))?$/.exec(version);
  if (!match) throw new Error('Invalid Android version: ' + version);
  const [major, minor, patch] = match.slice(1, 4).map(Number);
  const n = Number(match[5]);
  const slot = match[4] === 'beta' ? n : match[4] === 'preview' ? 900 + n : 999;
  const code = ((major * 100 + minor) * 1000 + patch) * 1000 + slot;
  if (minor >= 100 || patch >= 1000 || code > 2100000000 ||
      (match[4] === 'beta' && n >= 900) || (match[4] === 'preview' && n >= 99)) {
    throw new Error('Android versionCode out of range: ' + version);
  }
  return code;
}

// Run only in a disposable checkout. The account and Link clients send
// CARGO_PKG_VERSION independently of the version in AndroidManifest.xml.
export function projectAndroidVersion(root, version) {
  const build = androidVersionCode(version);
  const mobile = path.join(root, 'src/apps/mobile-nsh');
  const appFile = path.join(mobile, 'nsh.json');
  const cargoFile = path.join(mobile, 'native/Cargo.toml');
  const app = JSON.parse(readFileSync(appFile, 'utf8'));
  const cargo = readFileSync(cargoFile, 'utf8');
  if (app.id !== 'com.openbitfun.mobile' || !/^version = "[^"]+"$/m.test(cargo)) {
    throw new Error('Unexpected mobile manifest');
  }
  writeFileSync(appFile, JSON.stringify({ ...app, version, build }, null, 2) + '\n');
  writeFileSync(cargoFile, cargo.replace(/^version = "[^"]+"$/m, `version = "${version}"`));
  return build;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [, , version, root] = process.argv;
  console.log(root ? projectAndroidVersion(root, version) : androidVersionCode(version));
}
