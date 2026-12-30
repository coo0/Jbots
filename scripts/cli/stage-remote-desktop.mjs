// Stages and verifies the CLI's standalone `openbitfun-rustdesk` sidecar unit
// (`resources/openbitfun-rustdesk/`), which CLI self-updates replace atomically.
import { spawnSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { RUSTDESK_NOTICES, rustdeskBinaryName, verifyMediaPackage, WINDOWS_SERVICE } from '../remote-desktop-package.mjs';

const [source, output, verification, release] = process.argv.slice(2);
const windows = process.platform === 'win32';
const binary = rustdeskBinaryName(windows);

if (!source || !output) {
  throw new Error('Expected a source directory (or --verify) and a staging directory');
}

// Accept either a directory that directly contains `openbitfun-rustdesk`, or one
// with a `rustdesk` directory (a provisioned release directory). The Windows
// service is a Cargo output, so it is in the release directory itself.
function sourceFile(directory, file) {
  const nested = join(directory, 'rustdesk');
  const media = !existsSync(join(directory, binary)) && existsSync(join(nested, binary)) ? nested : directory;
  return join(file === WINDOWS_SERVICE ? directory : media, file);
}
const files = [binary, ...RUSTDESK_NOTICES, ...(windows ? [WINDOWS_SERVICE] : [])];

if (source === '--verify') {
  verifyMediaPackage(output, { cli: true, windows, requireRustdesk: true });
  if (verification === '--source') {
    for (const file of files) {
      if (!readFileSync(sourceFile(release, file)).equals(readFileSync(join(output, file)))) {
        throw new Error('Installed Remote Desktop file differs from its source: ' + file);
      }
    }
  }
  if (verification === '--probe') {
    const result = spawnSync(join(output, binary), ['--probe'], {
      encoding: 'utf8',
      timeout: 15_000,
      windowsHide: true,
    });
    if (result.status !== 0) {
      throw new Error(`Packaged openbitfun-rustdesk could not start: ${result.error?.message ?? result.stderr}`);
    }
    const info = JSON.parse(result.stdout);
    if (
      !Number.isInteger(info.protocol) ||
      info.engine !== 'rustdesk' ||
      !['screen', 'input', 'portal', 'hevc'].every(k => typeof info[k] === 'boolean')
    ) {
      throw new Error('Invalid packaged openbitfun-rustdesk probe response');
    }
  }
  process.exit(0);
}

mkdirSync(output, { recursive: true });
for (const file of files) copyFileSync(sourceFile(source, file), join(output, file));
if (!windows) chmodSync(join(output, binary), 0o755);
if (!windows) {
  const libSrc = sourceFile(source, 'lib');
  if (lstatSync(libSrc, { throwIfNoEntry: false })?.isDirectory()) {
    const libDst = join(output, 'lib');
    mkdirSync(libDst, { recursive: true });
    for (const entry of readdirSync(libSrc)) {
      if (!entry.includes('.so')) continue;
      const srcPath = join(libSrc, entry);
      if (lstatSync(srcPath, { throwIfNoEntry: false })?.isFile()) {
        copyFileSync(srcPath, join(libDst, entry));
      }
    }
  }
}
verifyMediaPackage(output, { cli: true, windows, requireRustdesk: true });
