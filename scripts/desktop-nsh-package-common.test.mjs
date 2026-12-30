import assert from 'node:assert/strict';
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative, resolve } from 'node:path';
import test from 'node:test';

import {
  backendCargoArgs,
  desktopCargoEnv,
  backendEnv,
  backendResources,
  buildNativeUiAsync,
  cargoOutDir,
  computeNativeUiFingerprint,
  copyResources,
  copyUiBundle,
  dshProfileResource,
  nativeUiStampPath,
  parseArgs,
  planNativeUiBuild,
  prepareDesktopPackage,
  preserveLegacyPackages,
  productIcon,
  remoteDesktopResource,
  resolvePackageProduct,
  root,
  runnerCargoArgs,
  runnerTargetDir,
  shouldParallelizeCargo,
  stageRunnerBinary,
  stampDevAppIdentity,
  writeWebBundleManifest,
} from './desktop-nsh-package-common.mjs';
import { verifyMediaPackage } from './remote-desktop-package.mjs';
import { desktopDevServerArgs } from './desktop-nsh-dev.mjs';
import { desktopPackageFiles, releaseFiles, releasePlatforms } from './release-assets.mjs';
import { bundleIdOf, readUiBundleManifest } from './write-ui-bundle-manifest.mjs';

const ACME = join(root, 'products', 'fixtures', 'acme', 'product.jsonc');

test('desktop hot reload uses a loopback dev server and enables runner support explicitly', () => {
  const serverOptions = ['--server-only', '--host', '127.0.0.1', '--port', '0'];
  assert.deepEqual(desktopDevServerArgs('darwin'), ['dev', 'src/apps/desktop-nsh', ...serverOptions]);
  for (const platform of ['win32', 'linux']) {
    assert.deepEqual(desktopDevServerArgs(platform), [
      'dev', 'src/apps/desktop-nsh/BundledFontsApp.tsx', ...serverOptions,
    ]);
  }
  const features = (options) => {
    const args = runnerCargoArgs(options);
    return args[args.indexOf('--features') + 1];
  };
  assert.equal(features({ profile: 'desktop-dev', devServer: true }), 'runner,dev-server');
  assert.equal(features({ profile: 'desktop-dev' }), 'runner');
  assert.equal(features({ profile: 'release' }), 'runner');
});

test('package arguments carry the product definition and keep the build options', () => {
  const options = parseArgs(['--', '--profile', 'release-fast', '--product-config', ACME, '--skip-build']);
  assert.equal(options.profile, 'release-fast');
  assert.equal(options.profileDir, 'release-fast');
  assert.equal(options.productConfig, ACME);
  assert.equal(options.skipBuild, true);
  assert.equal(options.updaterArchive, false);
  const defaults = parseArgs([]);
  assert.equal(defaults.profile, 'release');
  assert.equal(defaults.productConfig, undefined);
  assert.equal(parseArgs(['--profile', 'dev']).profileDir, 'debug');
});

test('desktop:build --no-web never packages or updates a previous web bundle', async t => {
  const out = mkdtempSync(join(tmpdir(), 'openbitfun-package-no-web-'));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  const site = join(out, 'web-release', 'OpenBitFun');
  mkdirSync(site, { recursive: true });
  writeFileSync(join(site, 'index.html'), 'previous');
  const manifest = join(site, 'ui-bundle.json');
  writeFileSync(manifest, 'previous');
  assert.equal(parseArgs([], {}).skipWeb, false);
  assert.equal(parseArgs(['--no-web'], {}).skipWeb, true);
  for (const options of [
    parseArgs(['--', '--skip-build', '--no-web'], {}),
    parseArgs(['--skip-build'], { OPENBITFUN_DESKTOP_WEB_UI: 'off' }),
  ]) {
    const { webSite } = await prepareDesktopPackage(out, options);
    assert.equal(webSite, null);
    assert.ok(!backendResources({ webSite }).some(([, name]) => name === 'nsh-web'));
    assert.equal(readFileSync(manifest, 'utf8'), 'previous');
  }
});

test('JBots cannot package an unstamped upstream web bundle', async t => {
  const out = mkdtempSync(join(tmpdir(), 'jbots-web-'));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  const site = join(out, 'web-release', 'OpenBitFun');
  mkdirSync(site, { recursive: true });
  writeFileSync(join(site, 'index.html'), 'upstream');
  await assert.rejects(
    prepareDesktopPackage(out, { skipBuild: true }, {}, { productId: 'jbots', displayName: 'JBots' }),
    /requires a prebuilt web UI stamp/,
  );
});

test('local desktop packages match every public target, independently of host architecture', () => {
  const version = '2.0.0-beta.6';
  for (const platform of releasePlatforms) {
    const { os, target, name } = platform;
    const local = desktopPackageFiles({ appName: 'OpenBitFun', version, os, arch: target });
    const ext = { windows: 'exe', macos: 'dmg', linux: 'tar.gz' }[os];
    assert.equal(local.installer, `OpenBitFun-Desktop-${version}-${name}.${ext}`);
    assert.equal(local.updater, os === 'macos' ? `OpenBitFun-Desktop-${version}-${name}.app.tar.gz` : undefined);
    const published = releaseFiles(version, platform);
    assert.equal(published.installer, local.installer);
    assert.equal(published.updater, local.updater);
  }
  assert.throws(() => desktopPackageFiles({ version, os: 'linux', arch: 'unknown' }), /Unsupported desktop architecture/);
});

test('rebuilding preserves the old Windows installer and ZIPs without mixing versions or products', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'openbitfun-legacy-packages-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const artifact = { appName: 'OpenBitFun', version: '2.0.0', os: 'windows', arch: 'x86_64-pc-windows-msvc' };
  const previous = ['.zip', '-installer.exe', '-installer.zip', '-installer.exe.sig']
    .map(suffix => `OpenBitFun-nsh_2.0.0_x64-windows${suffix}`);
  const retained = [
    desktopPackageFiles(artifact).installer, 'OpenBitFun-nsh_2.0.1_x64-windows-installer.exe',
    'OpenBitFun-nsh_2.0.0_arm64-windows-installer.exe', 'Acme-nsh_2.0.0_x64-windows.zip', 'notes.txt',
  ];
  for (const file of [...previous, ...retained]) writeFileSync(join(dir, file), file);
  preserveLegacyPackages(dir, artifact);
  preserveLegacyPackages(dir, artifact);
  const backups = readdirSync(dir).filter(name => name.startsWith('previous-packages-'));
  assert.equal(backups.length, 1);
  assert.deepEqual(readdirSync(dir).sort(), [...retained, ...backups].sort());
  for (const file of previous) assert.equal(readFileSync(join(dir, backups[0], file), 'utf8'), file);
});

test('the desktop backend and its media helpers come from the selected Cargo tree', () => {
  const options = { profileDir: 'release', target: 'aarch64-apple-darwin' };
  const base = { CARGO_TARGET_DIR: join(tmpdir(), 'openbitfun-isolated') };
  const { productEnv } = resolvePackageProduct({});
  const acme = resolvePackageProduct({ productConfig: ACME });
  assert.equal(
    cargoOutDir(options, backendEnv(productEnv, base)),
    join(base.CARGO_TARGET_DIR, options.target, options.profileDir),
  );
  assert.equal(
    cargoOutDir(options, backendEnv(acme.productEnv, base)),
    join(acme.productEnv.CARGO_TARGET_DIR, options.target, options.profileDir),
  );
});

test('only a custom product changes the backend build', () => {
  const openbitfun = resolvePackageProduct({});
  assert.deepEqual(openbitfun.productEnv, {});
  assert.equal(openbitfun.identity.fileStem, 'OpenBitFun');

  const acme = resolvePackageProduct({ productConfig: ACME });
  assert.equal(acme.productEnv.OPENBITFUN_PRODUCT_ID, 'acme');
  assert.equal(acme.productEnv.OPENBITFUN_DATA_NAMESPACE, 'acme');
  assert.equal(acme.productEnv.OPENBITFUN_HIDDEN_DATA_DIRECTORY, '.acme');
  const targetRoot = resolve(root, process.env.CARGO_TARGET_DIR || 'target');
  assert.match(relative(targetRoot, acme.productEnv.CARGO_TARGET_DIR), /^\.product-cache[\\/][a-f0-9]{24}[\\/]desktop$/);
  // The backend library of a custom product is read from its own target dir;
  // the product-agnostic runner keeps the regular one.
  const options = { profileDir: 'release', target: undefined };
  assert.equal(cargoOutDir(options, {}), join(root, 'target', 'release'));
  assert.equal(cargoOutDir(options, acme.productEnv), join(acme.productEnv.CARGO_TARGET_DIR, 'release'));

  const env = backendEnv(acme.productEnv, { TAURI_UPDATER_PUBKEY: 'key' });
  assert.equal(env.OPENBITFUN_NATIVE_UPDATER_PUBKEY, 'key');
  assert.equal(env.OPENBITFUN_PRODUCT_ID, 'acme');
});

test('the DeepSeek Harness profile is copied when built and reported when not', () => {
  const missing = join(mkdtempSync(join(tmpdir(), 'openbitfun-dsh-')), 'dist-profile');
  assert.equal(dshProfileResource(missing), null);
  mkdirSync(missing);
  writeFileSync(join(missing, '.openbitfun-bridge.json'), '{"profile":"openbitfun-acp"}');
  assert.deepEqual(dshProfileResource(missing), [missing, 'resources/dsh-profile']);

  const pairs = backendResources({
    webSite: '/web',
    dshProfile: [missing, 'resources/dsh-profile'],
  });
  const destinations = pairs.map(([, dest]) => dest);
  assert.ok(destinations.includes('resources/dsh-profile'));
  assert.ok(destinations.includes('resources/worker_host.js'));
  assert.ok(destinations.includes('resources/agent-companion-pets'));
});

test('desktop packages copy required licenses and keep CC Switch exclusive to JBots', t => {
  const out = mkdtempSync(join(tmpdir(), 'openbitfun-package-licenses-'));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  const source = join(out, 'source');
  mkdirSync(source);
  writeFileSync(join(source, 'bundle.nshc'), 'bytecode');

  const shared = new Map([
    ['LICENSE', 'LICENSE'],
    ['THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_NOTICES.md'],
    ['third-party/easytier/LICENSE', 'third_party/easytier/LICENSE'],
  ]);
  const pairs = backendResources({}).filter(([, dest]) => shared.has(dest));
  assert.deepEqual(pairs.map(([, dest]) => dest).sort(), [...shared.keys()].sort());
  copyResources(pairs, out);
  for (const [dest, src] of shared) {
    assert.deepEqual(readFileSync(join(out, dest)), readFileSync(join(root, src)));
  }
  assert.throws(() => copyResources([[join(out, 'missing'), 'LICENSE', true]], out), /missing required package resource/);

  for (const identity of [
    resolvePackageProduct({}).identity,
    resolvePackageProduct({ productConfig: ACME }).identity,
    resolvePackageProduct({ productConfig: join(root, 'products/jbots/product.jsonc') }).identity,
  ]) {
    const dest = join(out, identity.productId, 'nsh');
    copyUiBundle(source, dest, identity);
    for (const name of ['LICENSE-APACHE', 'NOTICE']) {
      assert.deepEqual(readFileSync(join(dest, 'third-party/quickjs-jit-stdlib', name)),
        readFileSync(join(root, 'third_party/quickjs-jit-stdlib', name)));
    }
    const ccSwitch = join(dest, 'third-party/cc-switch');
    if (identity.productId === 'jbots') {
      assert.deepEqual(readFileSync(join(ccSwitch, 'LICENSE.txt')), readFileSync(join(root,
        'src/crates/services/services-integrations/src/jbots_usage/LICENSE-CC-SWITCH.txt')));
      assert.match(readFileSync(join(ccSwitch, 'NOTICE.txt'), 'utf8'), /farion1231\/cc-switch.*\n.*LICENSE\.txt/);
    } else {
      assert.ok(!existsSync(ccSwitch));
    }
  }
  const harmonyUi = join(out, 'harmony-ui');
  copyUiBundle(source, harmonyUi);
  assert.ok(!existsSync(join(harmonyUi, 'third-party')));
});

test('desktop backend builds openbitfun-rd-service only for Windows', () => {
  for (const [options, expected] of [
    [{ platform: 'win32' }, true],
    [{ platform: 'win32', env: { JBOTS_DESKTOP_VERSION: '2.0.6' } }, false],
    [{ platform: 'darwin' }, false],
    [{ platform: 'linux' }, false],
    [{ platform: 'darwin', target: 'x86_64-pc-windows-msvc' }, true],
    [{ platform: 'win32', target: 'aarch64-apple-darwin' }, false],
  ]) {
    const args = backendCargoArgs({ profile: 'release', ...options });
    assert.equal(args.some((arg, i) => arg === '--bin' && args[i + 1] === 'openbitfun-rd-service'), expected);
    assert.ok(!args.includes('openbitfun-rd-stream'));
  }
});

test('native layouts verify the Windows service and staged openbitfun-rustdesk notices', t => {
  const out = mkdtempSync(join(tmpdir(), 'openbitfun-media-package-'));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  for (const platform of ['linux', 'windows', 'macos']) {
    const folder = join(out, platform);
    const bin = platform === 'macos' ? join(folder, 'MacOS') : folder;
    const resources = platform === 'macos' ? join(folder, 'Resources') : folder;
    const helpers = platform === 'macos' ? join(folder, 'Helpers') : null;
    const windows = platform === 'windows';
    const suffix = windows ? '.exe' : '';
    const verify = (requireRustdesk = false) =>
      verifyMediaPackage(bin, { resources, helpers, windows, requireRustdesk });
    mkdirSync(bin, { recursive: true });
    if (windows) {
      assert.throws(() => verify(false), /openbitfun-rd-service/);
      writeFileSync(join(bin, 'openbitfun-rd-service.exe'), 'service', { mode: 0o755 });
    }
    verify(false);

    const rdDir = join(resources, 'remote-desktop', 'rustdesk');
    const binaryDir = helpers ?? rdDir;
    mkdirSync(rdDir, { recursive: true });
    mkdirSync(binaryDir, { recursive: true });
    assert.throws(() => verify(true), /openbitfun-rustdesk/);
    writeFileSync(join(binaryDir, 'openbitfun-rustdesk' + suffix), 'rustdesk', { mode: 0o755 });
    writeFileSync(join(rdDir, 'LICENCE'), 'AGPL-3.0');
    assert.throws(() => verify(true), /NOTICES\.txt/);
    writeFileSync(join(rdDir, 'NOTICES.txt'), 'bobleer/rustdesk');
    verify(true);

    const extra = join(resources, 'remote-desktop', 'other-component');
    mkdirSync(extra);
    assert.throws(() => verify(), /Unexpected Remote Desktop package entry.*other-component/);
    rmSync(extra, { recursive: true });

    if (platform === 'macos') {
      const helperAppExe = join(helpers, 'openbitfun-rd.app', 'Contents', 'MacOS', 'openbitfun-rd');
      mkdirSync(join(helpers, 'openbitfun-rd.app', 'Contents', 'MacOS'), { recursive: true });
      writeFileSync(helperAppExe, 'openbitfun-rd-client', { mode: 0o755 });
      verify(true);
      // Reject stale Mach-O binary left inside Contents/Resources/remote-desktop/rustdesk.
      writeFileSync(join(rdDir, 'openbitfun-rustdesk'), 'misplaced', { mode: 0o755 });
      assert.throws(() => verify(true), /Contents\/Helpers/);
      rmSync(join(rdDir, 'openbitfun-rustdesk'));
      verify(true);
    }
  }
});

test('package resource paths are the ones the backend resolvers look for', () => {
  // Resource root: `Contents/Resources` (macOS, the executable's `../Resources`)
  // or the executable's directory (Windows, Linux).
  const dsh = readFileSync(join(root, 'src/crates/interfaces/acp/src/client/dsh_profile.rs'), 'utf8');
  assert.match(dsh, /directory\.join\("resources"\)\.join\("dsh-profile"\)/);
  assert.match(dsh, /\.join\("Resources"\)\s*\.join\("resources"\)\s*\.join\("dsh-profile"\)/);
  const pets = readFileSync(join(root, 'src/apps/desktop/src/api/companion_pet_api.rs'), 'utf8');
  assert.match(pets, /const BUILTIN_DIR: &str = "agent-companion-pets"/);
  assert.match(pets, /parent\.join\("Resources"\)\.join\("resources"\)\.join\(BUILTIN_DIR\)/);
});

test('the packaged UI bundle carries the product identity in app.json', () => {
  const source = mkdtempSync(join(tmpdir(), 'openbitfun-nsh-out-'));
  writeFileSync(join(source, 'app.json'), JSON.stringify({ id: 'com.openbitfun.desktop', window: { title: 'OpenBitFun' } }));
  writeFileSync(join(source, 'bundle.nshc'), 'bytecode');
  writeFileSync(join(source, 'bundle.js'), 'plain');
  writeFileSync(join(source, 'bundle.js.map'), 'map');
  const dest = join(mkdtempSync(join(tmpdir(), 'openbitfun-nsh-pkg-')), 'nsh');
  const { identity } = resolvePackageProduct({ productConfig: ACME });
  copyUiBundle(source, dest, identity);
  const appJson = JSON.parse(readFileSync(join(dest, 'app.json'), 'utf8'));
  assert.deepEqual(appJson, { id: 'com.acme.desktop', name: 'Acme Desktop', window: { title: 'Acme Desktop' } });
  assert.ok(existsSync(join(dest, 'bundle.nshc')));
  assert.ok(!existsSync(join(dest, 'bundle.js')));
  assert.ok(!existsSync(join(dest, 'bundle.js.map')));
});

test('products without declared icons use the committed OpenBitFun icons', () => {
  const { identity } = resolvePackageProduct({});
  for (const platform of ['macos', 'windows', 'linux']) {
    assert.ok(existsSync(productIcon(identity, platform)), platform);
  }
  assert.equal(productIcon({ icons: { macos: '/brand/app.icns' } }, 'macos'), '/brand/app.icns');
});

test('Windows development identity can be stamped in a clean checkout', (t) => {
  const work = mkdtempSync(join(tmpdir(), 'openbitfun-windows-dev-icon-'));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const icons = join(work, 'src', 'apps', 'desktop', 'icons');
  mkdirSync(icons, { recursive: true });
  writeFileSync(join(icons, 'openbitfun-app-icon.ico'), 'icon fixture');
  const appDir = join(work, 'target', 'desktop-nsh', 'nsh');
  stampDevAppIdentity(appDir, work, 'win32');
  assert.equal(readFileSync(join(appDir, 'icon.ico'), 'utf8'), 'icon fixture');
});

test('the packaged web bundle carries its ui-bundle.json, over the untouched files and the product id', () => {
  const site = mkdtempSync(join(tmpdir(), 'nsh-web-'));
  writeFileSync(join(site, 'index.html'), '<!doctype html>');
  writeFileSync(join(site, 'index.html.br'), 'br');
  const bundleId = writeWebBundleManifest(site, { productId: 'acme' });
  const { manifest, bundleId: read } = readUiBundleManifest(site);
  assert.equal(read, bundleId);
  assert.equal(bundleIdOf(manifest), bundleId);
  assert.equal(manifest.product, 'acme');
  assert.equal(readFileSync(join(site, 'index.html'), 'utf8'), '<!doctype html>');
  // No web bundle: reported, nothing written, the package answers ui_bundle_unavailable.
  const empty = mkdtempSync(join(tmpdir(), 'nsh-web-empty-'));
  assert.equal(writeWebBundleManifest(empty, { productId: 'openbitfun' }), null);
  assert.equal(existsSync(join(empty, 'ui-bundle.json')), false);
});

test('native UI build planning skips up-to-date bundles and keeps stamps outside nshOut', async (t) => {
  const work = mkdtempSync(join(tmpdir(), 'openbitfun-native-ui-plan-'));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  mkdirSync(join(work, 'src/nsh-ui/src'), { recursive: true });
  mkdirSync(join(work, 'src/apps/desktop-nsh/src'), { recursive: true });
  writeFileSync(join(work, 'package.json'), JSON.stringify({ version: '2.0.0' }));
  writeFileSync(join(work, 'src/nsh-ui/App.tsx'), 'export const a = 1;\n');
  writeFileSync(join(work, 'src/apps/desktop-nsh/App.tsx'), 'export const b = 1;\n');

  const fp1 = computeNativeUiFingerprint({ rootDir: work, target: 'aarch64-apple-darwin', release: false, nshVersion: '0.7.0' });
  const fpRelease = computeNativeUiFingerprint({ rootDir: work, target: 'aarch64-apple-darwin', release: true, nshVersion: '0.7.0' });
  const fpWin = computeNativeUiFingerprint({ rootDir: work, target: 'x86_64-pc-windows-msvc', release: false, nshVersion: '0.7.0' });
  assert.equal(fp1.apple, true);
  assert.equal(fpWin.apple, false);
  assert.notEqual(fp1.fingerprint, fpRelease.fingerprint);
  assert.notEqual(fp1.fingerprint, fpWin.fingerprint);
  const control = join(work, 'design-system/packages/nsh-ui/src/progress.tsx');
  mkdirSync(join(work, 'design-system/packages/nsh-ui/src'), { recursive: true });
  writeFileSync(control, 'export const trackHeight = 6;');
  const withControl = computeNativeUiFingerprint({ rootDir: work, target: 'aarch64-apple-darwin', nshVersion: '0.7.0' });
  assert.notEqual(fp1.fingerprint, withControl.fingerprint);
  writeFileSync(control, 'export const trackHeight = 7;');
  assert.notEqual(computeNativeUiFingerprint({ rootDir: work, target: 'aarch64-apple-darwin', nshVersion: '0.7.0' }).fingerprint,
    withControl.fingerprint);

  const nshOut = join(work, 'out', 'nsh');
  mkdirSync(nshOut, { recursive: true });
  writeFileSync(join(nshOut, 'bundle.nshc'), 'bytecode');
  writeFileSync(join(nshOut, 'app.json'), '{"name":"OpenBitFun"}');
  const stampFile = nativeUiStampPath(nshOut);
  assert.equal(stampFile.startsWith(`${nshOut}${join('/', '')}`), false, 'stamp must live outside nshOut');
  assert.equal(planNativeUiBuild({ nshOut, fingerprint: fp1.fingerprint, apple: true }).shouldBuild, true);

  writeFileSync(stampFile, JSON.stringify({ schema: 6, fingerprint: fp1.fingerprint, apple: true }));
  assert.equal(planNativeUiBuild({ nshOut, fingerprint: fp1.fingerprint, apple: true }).shouldBuild, false);
  assert.equal(planNativeUiBuild({ nshOut, fingerprint: fp1.fingerprint, apple: true, force: true }).shouldBuild, true);

  const prebuilt = () => buildNativeUiAsync({
    nshOut, target: 'x86_64-pc-windows-msvc', env: { OPENBITFUN_PREBUILT_UI: '1' },
  });
  writeFileSync(stampFile, JSON.stringify({ schema: 6, ...fpWin }));
  assert.equal(planNativeUiBuild({ nshOut, ...fpWin }).shouldBuild, true);
  await assert.rejects(prebuilt, /missing bundled font notices/);
  mkdirSync(join(nshOut, 'third-party/fonts/fira-code'), { recursive: true });
  writeFileSync(join(nshOut, 'third-party/fonts/fira-code/LICENSE.txt'), 'Fira Code license');
  assert.equal(planNativeUiBuild({ nshOut, ...fpWin }).shouldBuild, false);
  assert.equal((await prebuilt()).built, false);

  // Old prebuilt bundles still carry the former bundled UI fonts.
  writeFileSync(stampFile, JSON.stringify({ schema: 5, ...fpWin }));
  assert.equal(planNativeUiBuild({ nshOut, ...fpWin }).shouldBuild, true);
  await assert.rejects(prebuilt, /stamp .* is invalid/);
});

test('runner builds in isolated target/desktop-nsh-runner and stages next to backend lib', (t) => {
  const work = mkdtempSync(join(tmpdir(), 'openbitfun-runner-stage-'));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const env = { CARGO_TARGET_DIR: work };
  assert.equal(runnerTargetDir(env), join(work, 'desktop-nsh-runner'));

  const binName = process.platform === 'win32' ? 'openbitfun-nsh.exe' : 'openbitfun-nsh';
  const runnerSrc = join(runnerTargetDir(env), 'desktop-dev', binName);
  mkdirSync(join(runnerTargetDir(env), 'desktop-dev'), { recursive: true });
  writeFileSync(runnerSrc, 'runner-v1');
  const dest = stageRunnerBinary({ profileDir: 'desktop-dev', target: undefined, env });
  assert.equal(dest, join(work, 'desktop-dev', binName));
  assert.equal(readFileSync(dest, 'utf8'), 'runner-v1');
  // Explicit src overrides runnerTargetDir (e.g. when Cargo outputs to workspace ./target).
  const altSrc = join(work, 'alt-runner-target', 'desktop-dev', binName);
  mkdirSync(join(work, 'alt-runner-target', 'desktop-dev'), { recursive: true });
  writeFileSync(altSrc, 'runner-v2-alt');
  const altDest = stageRunnerBinary({ profileDir: 'desktop-dev', target: undefined, env, src: altSrc });
  assert.equal(altDest, dest);
  assert.equal(readFileSync(altDest, 'utf8'), 'runner-v2-alt');
  // Re-staging unchanged binary is a no-op; missing target fails loudly.
  assert.equal(stageRunnerBinary({ profileDir: 'desktop-dev', target: undefined, env, src: altSrc }), dest);
  assert.throws(
    () => stageRunnerBinary({ profileDir: 'desktop-dev', target: 'x86_64-pc-windows-msvc', env }),
    /Runner binary was not produced/,
  );

  assert.equal(shouldParallelizeCargo({ profile: 'desktop-dev', env: { CI: 'true' }, totalMemBytes: 8e9, managedBuildDir: false }), true);
  assert.equal(shouldParallelizeCargo({ profile: 'desktop-dev', env: {}, totalMemBytes: 64 * 1024 ** 3, managedBuildDir: true }), false);
  assert.equal(shouldParallelizeCargo({ profile: 'desktop-dev', env: { OPENBITFUN_PARALLEL_CARGO: '1' }, totalMemBytes: 64 * 1024 ** 3, managedBuildDir: true }), true);
  assert.equal(shouldParallelizeCargo({ profile: 'release', env: { CI: 'true' }, totalMemBytes: 32e9, managedBuildDir: false }), false);
  assert.equal(shouldParallelizeCargo({ profile: 'release', env: {}, totalMemBytes: 32 * 1024 ** 3, managedBuildDir: false }), true);
  assert.equal(shouldParallelizeCargo({ profile: 'release', env: { OPENBITFUN_PARALLEL_CARGO: '0' }, totalMemBytes: 64 * 1024 ** 3, managedBuildDir: false }), false);
  assert.equal(shouldParallelizeCargo({ profile: 'release', env: { OPENBITFUN_PARALLEL_CARGO: '1', CI: 'true' }, totalMemBytes: 8e9, managedBuildDir: false }), true);
});

test('copyResources prunes .gz and redundant raw files from nsh-web and docs from companion pets', (t) => {
  const work = mkdtempSync(join(tmpdir(), 'openbitfun-copy-filter-'));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const webSrc = join(work, 'web-src');
  mkdirSync(join(webSrc, 'assets'), { recursive: true });
  writeFileSync(join(webSrc, 'index.html'), '<!doctype html>');
  writeFileSync(join(webSrc, 'index.html.br'), 'br-index');
  writeFileSync(join(webSrc, 'index.html.gz'), 'gz-index');
  writeFileSync(join(webSrc, 'ui-bundle.json'), '{}');
  writeFileSync(join(webSrc, 'app.js'), 'raw-app');
  writeFileSync(join(webSrc, 'app.js.br'), 'br-app');
  writeFileSync(join(webSrc, 'app.js.gz'), 'gz-app');
  writeFileSync(join(webSrc, 'assets', 'icon.webp'), 'webp');

  const petsSrc = join(work, 'pets-src', 'girl');
  mkdirSync(petsSrc, { recursive: true });
  writeFileSync(join(petsSrc, 'pet.json'), '{}');
  writeFileSync(join(petsSrc, 'spritesheet.webp'), 'sheet');
  writeFileSync(join(petsSrc, 'preview.gif'), 'gif');
  writeFileSync(join(petsSrc, 'README.md'), 'doc');

  const dest = join(work, 'out');
  copyResources(
    [
      [webSrc, 'nsh-web'],
      [join(work, 'pets-src'), 'resources/agent-companion-pets'],
    ],
    dest,
  );

  assert.equal(existsSync(join(dest, 'nsh-web/index.html')), true);
  assert.equal(existsSync(join(dest, 'nsh-web/index.html.br')), true);
  assert.equal(existsSync(join(dest, 'nsh-web/index.html.gz')), false);
  assert.equal(existsSync(join(dest, 'nsh-web/ui-bundle.json')), true);
  assert.equal(existsSync(join(dest, 'nsh-web/app.js')), false);
  assert.equal(existsSync(join(dest, 'nsh-web/app.js.br')), true);
  assert.equal(existsSync(join(dest, 'nsh-web/app.js.gz')), false);
  assert.equal(existsSync(join(dest, 'nsh-web/assets/icon.webp')), true);

  assert.equal(existsSync(join(dest, 'resources/agent-companion-pets/girl/pet.json')), true);
  assert.equal(existsSync(join(dest, 'resources/agent-companion-pets/girl/spritesheet.webp')), true);
  assert.equal(existsSync(join(dest, 'resources/agent-companion-pets/girl/preview.gif')), false);
  assert.equal(existsSync(join(dest, 'resources/agent-companion-pets/girl/README.md')), false);
});

test('remoteDesktopResource enforces strict mode and selects only the RustDesk directory on every target', (t) => {
  const work = mkdtempSync(join(tmpdir(), 'openbitfun-rd-pkg-'));
  t.after(() => rmSync(work, { recursive: true, force: true }));

  const emptyDir = join(work, 'empty');
  mkdirSync(emptyDir, { recursive: true });
  assert.equal(remoteDesktopResource({ target: 'aarch64-apple-darwin', source: emptyDir, env: {} }), null);
  assert.throws(
    () => remoteDesktopResource({
      target: 'aarch64-apple-darwin',
      source: emptyDir,
      env: { OPENBITFUN_REQUIRE_REMOTE_DESKTOP_INSTALL: '1' },
    }),
    /Remote desktop sidecar missing/,
  );

  for (const target of ['aarch64-apple-darwin', 'x86_64-pc-windows-msvc', 'x86_64-unknown-linux-gnu']) {
    const source = join(work, target, 'cache');
    const rdDir = join(source, 'rustdesk');
    const binary = target.includes('windows') ? 'openbitfun-rustdesk.exe' : 'openbitfun-rustdesk';
    mkdirSync(join(source, 'other-component'), { recursive: true });
    writeFileSync(join(source, 'other-component', 'server'), 'unrelated executable');
    writeFileSync(join(source, 'cache.log'), 'unrelated file');
    mkdirSync(join(rdDir, 'client'), { recursive: true });
    writeFileSync(join(rdDir, binary), 'fake-rustdesk');
    writeFileSync(join(rdDir, 'client', 'viewer'), 'viewer');
    writeFileSync(join(rdDir, 'LICENCE'), 'AGPL-3.0');
    writeFileSync(join(rdDir, 'NOTICES.txt'), 'bobleer/rustdesk');

    const resource = remoteDesktopResource({
      target, source, env: { OPENBITFUN_REQUIRE_REMOTE_DESKTOP_INSTALL: '1' },
    });
    assert.deepEqual(resource, [rdDir, 'remote-desktop/rustdesk']);
    // macOS splits this resource between Helpers and Resources.
    if (target.includes('apple')) continue;
    const pairs = backendResources({ webSite: '/web', remoteDesktop: resource });
    assert.ok(pairs.includes(resource));
    const out = join(work, target, 'out');
    symlinkSync(binary, join(rdDir, 'current-link'));
    copyResources([resource], out);
    assert.deepEqual(readdirSync(join(out, 'remote-desktop')), ['rustdesk']);
    assert.equal(readFileSync(join(out, 'remote-desktop/rustdesk/client/viewer'), 'utf8'), 'viewer');
    const copiedLink = join(out, 'remote-desktop', 'rustdesk', 'current-link');
    assert.equal(lstatSync(copiedLink).isSymbolicLink(), true);
    assert.equal(readlinkSync(copiedLink), binary);
  }

  // Verify Rust runtime searches bundled app resources before user dev cache.
  const binariesRs = readFileSync(join(root, 'src/crates/services/remote-desktop/src/binaries.rs'), 'utf8');
  const bundledMatch = binariesRs.match(/parent\s*\.join\("Resources"\)\s*\.join\("remote-desktop"\)/);
  const homeIdx = binariesRs.indexOf('home.join(".openbitfun").join("remote-desktop")');
  assert.ok(bundledMatch && bundledMatch.index > 0 && homeIdx > bundledMatch.index);
});

test('Windows MSVC desktop releases use a static runtime without changing host or custom builds', () => {
  const options = { target: 'x86_64-pc-windows-msvc', profile: 'release' };
  const base = { CARGO_TARGET_DIR: 'custom' };
  assert.deepEqual(desktopCargoEnv(options, base), { ...base, RUSTFLAGS: '-C target-feature=+crt-static' });
  for (const key of ['RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS', 'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS']) {
    const env = { [key]: '-Ctarget-feature=-crt-static' };
    assert.equal(desktopCargoEnv(options, env), env);
  }
  for (const override of [{ target: undefined }, { target: 'x86_64-unknown-linux-gnu' },
    { target: 'x86_64-pc-windows-gnu' }, { profile: 'dev' }]) {
    assert.equal(desktopCargoEnv({ ...options, ...override }, base), base);
  }
});
