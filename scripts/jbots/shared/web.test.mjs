import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { brotliDecompressSync, gunzipSync } from 'node:zlib';
import { desktopWebSite, buildDesktopWebUiAsync, computeDesktopWebSourceFingerprint } from '../../build-desktop-web-ui.mjs';
import { writeUiBundleManifest } from '../../write-ui-bundle-manifest.mjs';
import { applyWebBrand, createWebEntry, webPolicy } from './web.mjs';

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'jbots-web-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}

test('Web exposes only public links and explicit capabilities', () => {
  const env = { JBOTS_ACCOUNT_URL: 'https://account.example/', JBOTS_RELAY_URL: 'https://relay.example/',
    JBOTS_ATLAS_URL: 'https://atlas.example/', JBOTS_UPDATE_URL: 'https://update.example/' };
  assert.equal(webPolicy(env).remote, false);
  const policy = webPolicy({ ...env, JBOTS_DIRECTORY_URL: 'https://directory.example/' });
  assert.equal(policy.remote, true);
  assert.equal(policy.account, true);
  assert.equal(policy.atlas, env.JBOTS_ATLAS_URL);
  assert.equal(policy.updates, false);
  assert.equal(policy.market, false);
  assert.equal(policy.skills, false);
  assert.doesNotMatch(JSON.stringify(policy), /account\.example|update\.example/);
});

test('isolated entry installs product before WebApp and can be removed', () => {
  const root = fileURLToPath(new URL('../../../', import.meta.url));
  const web = createWebEntry(root);
  const entry = join(root, web.entry);
  try {
    assert.match(readFileSync(entry, 'utf8'), /import ".\/install";\s*import "\.\/WebApp";/);
    const config = JSON.parse(readFileSync(join(entry, '..', 'nsh.json'), 'utf8'));
    assert.equal(config.id, 'com.jbots.web');
    assert.equal(config.name, 'JBots');
    assert.ok(existsSync(join(entry, '..', config.web.host)));
    const setup = readFileSync(join(entry, '..', 'install.ts'), 'utf8');
    assert.ok(setup.includes('installProductLinks('));
    assert.ok(setup.includes('setDesktopProductName("JBots")'));
    assert.ok(setup.includes('setDesktopArtwork('));
  } finally {
    web.cleanup();
  }
  assert.equal(existsSync(entry), false);
});

test('product assets invalidate only JBots fingerprints', t => {
  const rootDir = fixture(t);
  const fingerprint = product => computeDesktopWebSourceFingerprint({ rootDir, product, nshVersion: 'fixture' });
  const upstream = fingerprint('openbitfun');
  mkdirSync(join(rootDir, 'products/jbots/icons'), { recursive: true });
  mkdirSync(join(rootDir, 'scripts/jbots/shared'), { recursive: true });
  for (const file of ['scripts/jbots/shared/services.mjs', 'scripts/jbots/shared/web.mjs', 'products/jbots/services.jsonc', 'products/jbots/icons/app.png', 'src/nsh-ui/.jbots-web-temp/install.ts']) {
    const before = fingerprint('jbots');
    if (file.startsWith('src/')) mkdirSync(join(rootDir, 'src/nsh-ui/.jbots-web-temp'), { recursive: true });
    writeFileSync(join(rootDir, file), 'fixture');
    assert.equal(before === fingerprint('jbots'), file.startsWith('src/'));
    assert.equal(fingerprint('openbitfun'), upstream);
  }
});

test('brand files and compressed variants precede manifest and cross-product reuse fails', async t => {
  const outDir = fixture(t);
  const dir = join(outDir, 'JBots');
  mkdirSync(dir);
  const index = join(dir, 'index.html');
  writeFileSync(index, '<head><title>OpenBitFun</title></head><script id="nsh-app">{"id":"old"}</script>');
  writeFileSync(`${index}.gz`, 'old');
  writeFileSync(join(dir, 'manifest.webmanifest'), '{"scope":"./"}');
  const icon = join(outDir, 'source.png');
  writeFileSync(icon, 'fixture');
  applyWebBrand(outDir, { name: 'JBots', icon, mark: icon });
  assert.match(readFileSync(index, 'utf8'), /<title>JBots<\/title>.*jbots-mark\.png.*com\.jbots\.web/s);
  assert.deepEqual(gunzipSync(readFileSync(`${index}.gz`)), readFileSync(index));
  const metadata = JSON.parse(readFileSync(join(dir, 'manifest.webmanifest'), 'utf8'));
  assert.equal(metadata.name, 'JBots');
  assert.equal(metadata.scope, './');
  for (const file of ['index.html', 'manifest.webmanifest', ...metadata.icons.map(item => item.src)]) {
    assert.deepEqual(brotliDecompressSync(readFileSync(join(dir, `${file}.br`))), readFileSync(join(dir, file)));
  }
  const { bundleId } = writeUiBundleManifest(dir, { product: 'jbots', nsh: '0.6.1' });
  writeFileSync(join(outDir, '.build-stamp.json'), JSON.stringify({ schema: 1, product: 'jbots', bundleDirName: 'JBots', bundleId }));
  mkdirSync(join(outDir, 'OpenBitFun'));
  writeFileSync(join(outDir, 'OpenBitFun/index.html'), 'stale');
  assert.equal(desktopWebSite(outDir, { productId: 'jbots', displayName: 'JBots' }), dir);
  assert.throws(() => desktopWebSite(outDir, { productId: 'jbots', displayName: 'JBots', version: '0.0.0' }), /version mismatch/);
  assert.equal(desktopWebSite(outDir, null), join(outDir, 'OpenBitFun'));
  await assert.rejects(buildDesktopWebUiAsync({ outDir, env: { OPENBITFUN_PREBUILT_UI: '1' } }), /product mismatch/);
});
