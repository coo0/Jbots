import { createHash } from 'node:crypto';
import { copyFileSync, createReadStream, lstatSync, mkdirSync, mkdtempSync, readdirSync,
  readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { release } from './version.mjs';
import { desktopPackageFiles } from '../../release-assets.mjs';

export const platforms = JSON.parse(readFileSync(new URL('../../desktop-package-platforms.json', import.meta.url), 'utf8'));
export const hosts = {
  'linux-x64': ['linux', 'x64'],
  'windows-x64': ['win32', 'x64'],
  'macos-arm64': ['darwin', 'arm64'],
  'macos-x64': ['darwin', 'x64'],
};
export const version = release.desktop;
export const manifest = 'SHA256SUMS';

export function platformInfo(name) {
  const [platform, arch] = hosts[name];
  const { target } = platforms.find(entry => entry.name === name);
  const os = platform === 'win32' ? 'windows' : platform === 'darwin' ? 'macos' : 'linux';
  const { installer, updater } = desktopPackageFiles({ appName: 'JBots', version, os, arch: target });
  const files = platform === 'linux'
    ? [`JBots-${version}-x86_64.AppImage`]
    : platform === 'win32' ? [installer, `JBots-Desktop-${version}-windows-${arch}-portable.zip`] : [installer, updater];
  return { platform, arch, files };
}

export const packages = [
  ...Object.keys(hosts).flatMap(host => platformInfo(host).files),
  `JBots-${release.android}-${release.build}-android-arm64-v8a-debug.apk`,
  `JBots-Server-${release.fnos}-x86_64-debug.fpk`,
];
export const installers = packages.filter(file => !file.endsWith('.app.tar.gz'));

export async function checksums(dir, files) {
  const lines = [];
  for (const file of [...files].sort()) {
    const path = join(dir, file);
    const info = lstatSync(path);
    if (!info.isFile() || !info.size) throw new Error(`Missing or empty package: ${path}`);
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(path)) hash.update(chunk);
    lines.push(`${hash.digest('hex')}  ${file}\n`);
  }
  return lines.join('');
}

export async function collect(out = resolve('dist/jbots/release')) {
  if (process.env.JBOTS_VERSION !== undefined && process.env.JBOTS_VERSION !== version) {
    throw new Error('JBOTS_VERSION does not match the checked-out source');
  }
  if (lstatSync(out, { throwIfNoEntry: false })) throw new Error(`Release output already exists: ${out}`);
  const input = resolve('jbots-artifacts');
  const expected = Object.keys(hosts).map(name => `jbots-desktop-${version}-${name}`);
  // Draft workflows can also download a separate fnOS artifact here.
  for (const entry of readdirSync(input)) {
    if (entry.startsWith('jbots-desktop-') && !expected.includes(entry)) {
      throw new Error(`Unexpected desktop artifact: ${entry}`);
    }
  }
  mkdirSync(dirname(out), { recursive: true });
  const stage = mkdtempSync(`${out}.tmp-`);
  try {
    const allFiles = [];
    for (const name of Object.keys(hosts)) {
      const dir = join(input, `jbots-desktop-${version}-${name}`);
      const { files } = platformInfo(name);
      if (!lstatSync(dir).isDirectory()) throw new Error(`Expected artifact directory: ${dir}`);
      const entries = readdirSync(dir, { withFileTypes: true });
      const allowed = new Set([...files, manifest]);
      if (entries.length !== allowed.size || entries.some(entry => !entry.isFile() || !allowed.has(entry.name))) {
        throw new Error(`Unexpected artifact contents: ${dir}`);
      }
      for (const file of files) copyFileSync(join(dir, file), join(stage, file));
      if (readFileSync(join(dir, manifest), 'utf8') !== await checksums(stage, files)) {
        throw new Error(`Checksum mismatch: ${dir}`);
      }
      allFiles.push(...files);
    }
    writeFileSync(join(stage, manifest), await checksums(stage, allFiles));
    renameSync(stage, out);
  } catch (error) {
    rmSync(stage, { recursive: true, force: true });
    throw error;
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await collect();
}
