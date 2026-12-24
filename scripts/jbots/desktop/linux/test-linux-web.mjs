// Verify shipped Web assets from trusted release archives without starting the desktop app.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { basename, join, resolve } from 'node:path';
import { brotliDecompressSync } from 'node:zlib';
import { bundleIdOf, sha256Hex, validateManifest } from '../../../write-ui-bundle-manifest.mjs';

const brand = 'JBots';
const webId = 'com.jbots.web';
const icons = [
  { src: 'jbots-mark.png', sizes: '64x64', type: 'image/png' },
  { src: 'jbots-icon.png', sizes: '1024x1024', type: 'image/png' },
];
const readJson = path => JSON.parse(readFileSync(path, 'utf8'));
const validArchive = path => /(?:\.AppImage|\.deb|\.tar\.gz)$/.test(path);

function extract(archive, dir) {
  mkdirSync(join(dir, 'home'));
  const options = {
    cwd: dir,
    env: { PATH: '/usr/bin:/bin', LC_ALL: 'C', HOME: join(dir, 'home'), TMPDIR: dir },
    stdio: ['ignore', 'ignore', 'inherit'],
    windowsHide: true,
  };
  if (archive.endsWith('.AppImage')) {
    execFileSync(archive, ['--appimage-extract'], options);
    return join(dir, 'squashfs-root/JBots');
  }
  if (archive.endsWith('.deb')) {
    execFileSync('dpkg-deb', ['-x', archive, dir], options);
    return join(dir, 'opt/jbots');
  }
  execFileSync('tar', ['-xzf', archive], options);
  return join(dir, 'JBots');
}

function shippedFiles(dir, prefix = '') {
  const files = [];
  for (const entry of readdirSync(join(dir, prefix), { withFileTypes: true })) {
    if (entry.name.startsWith('.')) continue; // Same scope as ui-bundle.json.
    const path = `${prefix}${entry.name}`;
    if (entry.isDirectory()) files.push(...shippedFiles(dir, `${path}/`));
    else {
      assert.ok(entry.isFile(), `Not a regular Web file: ${path}`);
      files.push(path);
    }
  }
  return files;
}

function checkBytes(bytes, expected, path) {
  assert.equal(bytes.length, expected.size, `${path}: size differs from ui-bundle.json`);
  assert.equal(sha256Hex(bytes), expected.sha256, `${path}: digest differs from ui-bundle.json`);
}

function verify(app) {
  const pkg = readJson(join(app, 'openbitfun-package.json'));
  assert.equal(pkg.productId, 'jbots');
  assert.equal(pkg.displayName, brand);
  assert.equal(pkg.bundleId, 'com.jbots.desktop');
  assert.ok(typeof pkg.version === 'string' && pkg.version, 'Missing package version');

  const dir = join(app, 'nsh-web');
  assert.ok(lstatSync(dir).isDirectory(), 'nsh-web must be a real directory');
  const files = new Set(shippedFiles(dir));
  assert.ok(files.delete('ui-bundle.json'), 'Missing shipped ui-bundle.json');
  assert.ok(files.has('index.html'), 'The shipped index.html must also be available uncompressed');
  const manifest = validateManifest(readJson(join(dir, 'ui-bundle.json')));
  assert.equal(manifest.product, 'jbots');
  assert.equal(manifest.version, pkg.version);
  assert.equal(manifest.entry, 'index.html');
  assert.equal(manifest.files.find(file => file.path === manifest.entry).boot, true);

  const branded = new Map(['index.html', 'manifest.webmanifest', ...icons.map(icon => icon.src)].map(path => [path, null]));
  for (const file of manifest.files) {
    assert.ok(!file.path.endsWith('.gz'), `${file.path}: gzip is not shipped in Linux packages`);
    const plain = files.delete(file.path) ? readFileSync(join(dir, file.path)) : null;
    let identity = plain;
    // Linux packaging keeps index.html but can drop other identity copies when Brotli is present.
    if (file.br) {
      const path = `${file.path}.br`;
      assert.ok(files.delete(path), `Missing Brotli resource: ${path}`);
      const compressed = readFileSync(join(dir, path));
      checkBytes(compressed, file.br, path);
      identity = brotliDecompressSync(compressed, { maxOutputLength: Math.max(1, file.size) });
      if (plain) assert.ok(identity.equals(plain), `${path}: decoded bytes differ from the plain file`);
    }
    assert.ok(identity, `Missing Web resource: ${file.path}`);
    checkBytes(identity, file, file.path);
    if (branded.has(file.path)) {
      assert.ok(file.br, `Missing Brotli entry for branded resource: ${file.path}`);
      branded.set(file.path, identity);
    }
  }
  assert.deepEqual([...files].sort(), [], 'Unlisted Web resources in the package');
  for (const [path, bytes] of branded) assert.ok(bytes?.length, `Missing branded resource: ${path}`);

  const html = branded.get('index.html').toString('utf8');
  assert.deepEqual([...html.matchAll(/<title>([^<]*)<\/title>/gi)].map(match => match[1]), [brand]);
  const appScripts = [...html.matchAll(/<script\b[^>]*\sid=["']nsh-app["'][^>]*>([\s\S]*?)<\/script>/gi)];
  assert.equal(appScripts.length, 1, 'Expected one NSH app declaration');
  assert.equal(JSON.parse(appScripts[0][1]).id, webId);
  const favicons = [...html.matchAll(/<link\b[^>]*\srel=["'](?:shortcut )?icon["'][^>]*>/gi)];
  assert.equal(favicons.length, 1, 'Expected one favicon');
  assert.match(favicons[0][0], /\shref=["']jbots-mark\.png["']/);
  assert.doesNotMatch(html, /OpenBitFun needs JavaScript\./i);

  const pwa = JSON.parse(branded.get('manifest.webmanifest').toString('utf8'));
  assert.equal(pwa.id, webId);
  assert.equal(pwa.name, brand);
  assert.equal(pwa.short_name, brand);
  assert.deepEqual(pwa.icons, icons);
  for (const [path, source] of [['jbots-mark.png', 'tray-linux.png'], ['jbots-icon.png', 'app.png']]) {
    const expected = readFileSync(new URL(`../../../../products/jbots/icons/${source}`, import.meta.url));
    assert.ok(branded.get(path).equals(expected), `${path}: does not match the JBots product artwork`);
  }
  return bundleIdOf(manifest);
}

const archives = process.argv.slice(2);
if (!archives.length || !archives.every(validArchive)) {
  console.error('Usage: node scripts/jbots/test-linux-web.mjs IMAGE.AppImage|PACKAGE.deb|ARCHIVE.tar.gz [...]');
  process.exitCode = 2;
} else {
  let expectedBundle;
  for (const input of archives) {
    const dir = mkdtempSync('/tmp/jbots-web-check.');
    try {
      const id = verify(extract(resolve(input), dir));
      expectedBundle ??= id;
      assert.equal(id, expectedBundle, 'Packages from the same build must ship the same Web bundle');
      console.log(`${basename(input)}: shipped Web manifest, compression and branding verified (${id})`);
    } catch (error) {
      console.error(`${input}: ${error.message}`);
      process.exitCode = 1;
      break;
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  }
}
