import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { copyUiBundle, resolvePackageProduct } from '../../desktop-nsh-package-common.mjs';
import { desktopPackageIdentity } from '../../product-customization/projections.mjs';
import { buildUiBundleManifest } from '../../write-ui-bundle-manifest.mjs';
import { version } from './collect.mjs';
import { readRelease } from './read-version.mjs';
import { release } from './version.mjs';

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), 'jbots-version-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const dir = join(root, 'products/jbots');
  for (const name of ['mobile', 'fnos']) mkdirSync(join(dir, name), { recursive: true });
  const config = { version: '2.0.1', channel: 'preview', notes: 'test' };
  const save = overrides => writeFileSync(join(dir, 'release.jsonc'), '// preview\n' + JSON.stringify({ ...config, ...overrides }));
  save();
  writeFileSync(join(dir, 'mobile/android.json'), JSON.stringify({ id: 'com.jbots.mobile' }));
  writeFileSync(join(dir, 'fnos/manifest'), `appname=jbots-relay\r\nplatform=x86\r\nversion=@JBOTS_VERSION@\r\n`);
  return { root, config, save };
}

test('三端统一版本，安卓跨小版本和主版本递增，拒绝手动覆盖', t => {
  const { root, config, save } = fixture(t);
  for (const [version, build] of [['2.0.1', 17], ['2.0.2', 18], ['2.0.8', 24], ['2.0.9', 26], ['2.0.10', 27],
    ['2.0.999', 1016], ['2.1.0', 1017],
    ['2.999.999', 1000016], ['3.0.0', 1000017]]) {
    save({ version });
    assert.deepEqual(readRelease(root), { ...config, version, desktop: version, android: version, fnos: version, build });
  }
  for (const bad of [{ version: '2.0.0' }, { version: '2.1.1000' }, { version: '2.1000.0' },
    { version: '2.01.0' }, { version: '2102.0.1' }, { channel: 'stable' }, { desktop: '01.0.0' }, { version: '1.0.0\nbuild=99' }, { fnos: '1.0.0' },
    { android: '1.0.0' }, { build: 15 }, { build: 901 }, { build: 1.2 }, { notes: '' }, { unexpected: true }]) {
    save(bad);
    assert.throws(() => readRelease(root), /release.jsonc/);
  }
});

test('JBots 包内 NSH 使用统一发行版本，不使用旧 app.json 版本', t => {
  const { root, config } = fixture(t);
  const identity = desktopPackageIdentity({ rootDir: root, assembly: { productId: 'jbots', member: 'desktop', fallbackLocale: 'en' }, productNames: { en: 'JBots' } });
  assert.equal(identity.version, config.version);
  const source = join(root, 'input');
  mkdirSync(source);
  writeFileSync(join(source, 'app.json'), '{"version":"0.0.1"}');
  for (const platform of ['linux', 'win32', 'darwin']) {
    copyUiBundle(source, join(root, platform), identity, platform);
    assert.equal(JSON.parse(readFileSync(join(root, platform, 'app.json'))).version, config.version);
  }
});

test('默认产品保持原版，JBots 桌面、Web 与归集使用同一版本', t => {
  const { root } = fixture(t);
  const upstream = JSON.parse(readFileSync(new URL('../../../package.json', import.meta.url))).version;
  const original = resolvePackageProduct();
  assert.equal(original.version, upstream);
  assert.equal(original.productEnv.JBOTS_DESKTOP_VERSION, undefined);
  const custom = resolvePackageProduct({ productConfig: 'products/jbots/product.jsonc' });
  assert.equal(custom.version, release.desktop);
  assert.equal(custom.productEnv.JBOTS_DESKTOP_VERSION, release.desktop);
  assert.equal(version, release.desktop);
  writeFileSync(join(root, 'index.html'), '<title>Test</title>');
  for (const [product, expected] of [['openbitfun', upstream], ['jbots', release.desktop]]) {
    assert.equal(buildUiBundleManifest(root, { product, nsh: 'fixture' }).version, expected);
  }
});

test('Actions 输出仅限经过验证的六个单行字段', () => {
  const script = fileURLToPath(new URL('./version.mjs', import.meta.url));
  const actual = execFileSync(process.execPath, [script], { encoding: 'utf8', windowsHide: true });
  assert.equal(actual, ['version', 'channel', 'desktop', 'android', 'build', 'fnos'].map(key => `${key}=${release[key]}\n`).join(''));
});
