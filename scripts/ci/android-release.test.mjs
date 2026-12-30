import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { androidVersionCode, projectAndroidVersion } from './android-release.mjs';

test('Android upgrade order follows desktop beta, preview and stable versions', () => {
  const releases = ['2.0.0-beta.1', '2.0.0-beta.899', '2.0.0-preview.1', '2.0.0-preview.2',
    '2.0.0-preview.98', '2.0.0', '2.0.1-beta.1', '2.1.0', '3.0.0'];
  const codes = releases.map(androidVersionCode);
  assert.equal(codes[3], 200000902);
  assert.ok(codes.every((code, i) => code > (codes[i - 1] ?? 1)));
  for (const version of ['2.0.0-beta.900', '2.0.0-preview.99', '2.0.0-beta.0', '2.0.0-rc.1',
    '2.100.0', '2.1.1000', '21.0.0', '02.0.0', '2.0.0/../bad']) {
    assert.throws(() => androidVersionCode(version));
  }
});

test('the APK and the native controller identify the same release', t => {
  const root = mkdtempSync(path.join(tmpdir(), 'android-projection-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const app = path.join(root, 'src/apps/mobile-nsh');
  mkdirSync(path.join(app, 'native'), { recursive: true });
  const json = path.join(app, 'nsh.json');
  const cargo = path.join(app, 'native/Cargo.toml');
  writeFileSync(json, '{"id":"com.openbitfun.mobile","version":"2.0.0","build":1}');
  writeFileSync(cargo, '[package]\nversion = "2.0.0"\nrust-version = "1.97"\n');
  const version = '2.0.0-preview.2';
  projectAndroidVersion(root, version);
  assert.deepEqual(JSON.parse(readFileSync(json)), { id: 'com.openbitfun.mobile', version, build: 200000902 });
  assert.equal(readFileSync(cargo, 'utf8'), `[package]\nversion = "${version}"\nrust-version = "1.97"\n`);
});
