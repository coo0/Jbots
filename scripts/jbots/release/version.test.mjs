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
  const config = { ...release, version: '3.5.1', desktop: '3.4.9', android: '3.4.2', build: 900, fnos: '3.4.3' };
  const save = overrides => writeFileSync(join(dir, 'release.jsonc'), '// preview\n' + JSON.stringify({ ...config, ...overrides }));
  save();
  writeFileSync(join(dir, 'mobile/android.json'), JSON.stringify({ id: 'com.jbots.mobile', version: config.android, build: config.build }));
  writeFileSync(join(dir, 'fnos/manifest'), `appname=jbots-relay\r\nplatform=x86\r\nversion=${config.fnos}\r\n`);
  return { root, config, save };
}

test('发行号和三端独立版本分别校验，拒绝混版与输出注入', t => {
  const { root, config, save } = fixture(t);
  assert.deepEqual(readRelease(root), config);
  for (const bad of [{ channel: 'stable' }, { desktop: '01.0.0' }, { version: '1.0.0\nbuild=99' }, { fnos: '1.0.0' },
    { android: '1.0.0' }, { build: 15 }, { build: 901 }, { build: 1.2 }, { notes: '' }, { unexpected: true }]) {
    save(bad);
    assert.throws(() => readRelease(root), /release.jsonc/);
  }
});

test('JBots 包内 NSH 使用独立桌面版本，不使用发行号或旧 app.json 版本', t => {
  const { root, config } = fixture(t);
  const identity = desktopPackageIdentity({ rootDir: root, assembly: { productId: 'jbots', member: 'desktop', fallbackLocale: 'en' }, productNames: { en: 'JBots' } });
  assert.equal(identity.version, config.desktop);
  const source = join(root, 'input');
  mkdirSync(source);
  writeFileSync(join(source, 'app.json'), '{"version":"0.0.1"}');
  for (const platform of ['linux', 'win32', 'darwin']) {
    copyUiBundle(source, join(root, platform), identity, platform);
    assert.equal(JSON.parse(readFileSync(join(root, platform, 'app.json'))).version, config.desktop);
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
