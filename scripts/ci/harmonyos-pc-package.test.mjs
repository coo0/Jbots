import assert from 'node:assert/strict';
import test from 'node:test';
import { harmonyReleaseVersion, harmonyVersionCode, verifyPcPackage } from './harmonyos-pc-package.mjs';

test('HarmonyOS version codes order beta, preview, stable and the next patch without collisions', () => {
  const versions = ['2.0.0-beta.1', '2.0.0-beta.6', '2.0.0-beta.899',
     '2.0.0-preview.2', '2.0.0', '2.0.1-beta.1', '2.1.0', '3.0.0'];
  let last = 2000000; // Previously distributed developer build.
  for (const version of versions) {
    const code = harmonyVersionCode(version);
    assert.ok(code > last);
    last = code;
  }
  for (const version of ['2.0.0-beta.900', '2.0.0-beta.998', '2.0.0-beta.999',
    '2.0.0-preview.3', '2.100.0', '2.0.1000', '22.0.0', '2.0.0-rc.1']) {
    assert.throws(() => harmonyVersionCode(version));
  }
});

test('unsigned and signing jobs require the same PC-only arm64 package', () => {
  const files = ['libs/arm64-v8a/libopenbitfun_desktop_lib.so', 'libs/arm64-v8a/libnsh_platform_harmonyos.so'];
  const app = { bundleName: 'com.openbitfun.desktop', version: { name: '2.0.0', code: 200000999 } };
  const entry = { distro: { moduleType: 'entry' }, deviceType: ['2in1'], apiVersion: { compatible: 20 } };
  const pack = { app, modules: [entry] };
  assert.equal(verifyPcPackage(pack, files, '2.0.0'), 20);
  const preview = { ...app, version: { name: '2.0.0-preview.2', code: 200000902 } };
  assert.equal(verifyPcPackage({ ...pack, app: preview }, files, '2.0.0-preview.2'), 20);
  assert.throws(() => verifyPcPackage(pack, files, '2.0.0-preview.2'), /version/);
  assert.throws(() => verifyPcPackage(pack, files, '2.0.1'), /version/);
  assert.throws(() => verifyPcPackage(pack, files.slice(1), '2.0.0'), /Missing arm64/);
  assert.throws(() => verifyPcPackage({ ...pack, modules: [{ ...entry, deviceType: ['phone'] }] }, files, '2.0.0'), /entry module/);
});

test('only Preview 2 can project a different version from its base source', () => {
  assert.equal(harmonyReleaseVersion('v2.0.0-preview.2', '2.0.0'), '2.0.0-preview.2');
  assert.equal(harmonyReleaseVersion('v2.0.0-beta.6', '2.0.0-beta.6'), '2.0.0-beta.6');
  assert.equal(harmonyReleaseVersion('', '2.0.0'), '2.0.0');
  assert.equal(harmonyVersionCode('2.0.1-beta.998'), 200001998);
  assert.throws(() => harmonyReleaseVersion('v2.0.0-preview.2', '2.0.1'));
  assert.throws(() => harmonyReleaseVersion('v2.0.0-beta.6', '2.0.0'));
  assert.throws(() => harmonyReleaseVersion('v2.0.1', '2.0.0'));
  assert.throws(() => harmonyReleaseVersion('v2.0.0-preview.3', '2.0.0-preview.3'));
});
