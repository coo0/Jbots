import { configureWindowsTar } from './windows-tar.mjs';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { createReadStream, appendFileSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync,
  openSync, readFileSync, readSync, readdirSync, rmdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { plan } from './build.mjs';
import { desktopPackageFiles } from '../release-assets.mjs';

const { env } = process;
const platforms = JSON.parse(readFileSync('scripts/desktop-package-platforms.json', 'utf8'));
const hosts = {
  'linux-x64': ['linux', 'x64'],
  'windows-x64': ['win32', 'x64'],
  'macos-arm64': ['darwin', 'arm64'],
  'macos-x64': ['darwin', 'x64'],
};
const version = JSON.parse(readFileSync('package.json', 'utf8')).version;
const stage = resolve('dist/jbots-ci');
const profile = 'release-fast'; // Lets draft builds use the existing development-only DEB maintainer policy.
const manifest = 'SHA256SUMS';

function requireThat(condition, message) {
  if (!condition) throw new Error(message);
}

function run(command, args, { capture = false, ...options } = {}) {
  const result = spawnSync(command, args, {
    windowsHide: true, encoding: 'utf8', stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit', ...options,
  });
  if (result.error) throw result.error;
  requireThat(result.status === 0, `${command} failed (${result.signal ?? result.status})`);
  return result.stdout?.trim();
}
const capture = (command, ...args) => run(command, args, { capture: true });

function platformInfo(name) {
  const [platform, arch] = hosts[name];
  const { target } = platforms.find(entry => entry.name === name);
  const os = platform === 'win32' ? 'windows' : platform === 'darwin' ? 'macos' : 'linux';
  const { installer } = desktopPackageFiles({ appName: 'JBots', version, os, arch: target });
  const files = platform === 'linux'
    ? [`JBots-${version}-x86_64.AppImage`, `JBots-${version}-amd64.deb`]
    : platform === 'win32' ? [installer, `JBots-Desktop-${version}-windows-${arch}-portable.zip`] : [installer];
  return { platform, arch, files };
}

function verifyPe(file, machines) {
  const fd = openSync(file, 'r');
  try {
    const dos = Buffer.alloc(64);
    requireThat(readSync(fd, dos, 0, dos.length, 0) === dos.length && dos.readUInt16LE() === 0x5a4d,
      `Invalid DOS header: ${file}`);
    const pe = Buffer.alloc(6);
    requireThat(readSync(fd, pe, 0, pe.length, dos.readUInt32LE(60)) === pe.length &&
      pe.readUInt32LE() === 0x4550 && machines.includes(pe.readUInt16LE(4)), `Unexpected PE machine: ${file}`);
  } finally {
    closeSync(fd);
  }
}

function verifyElf(file) {
  const header = run('readelf', ['-h', file], { capture: true, env: { ...env, LC_ALL: 'C' } });
  requireThat(/^\s*Class:\s*ELF64\s*$/m.test(header) &&
    /^\s*Machine:\s*Advanced Micro Devices X86-64\s*$/m.test(header), `Expected x86-64 ELF: ${file}`);
}

async function checksums(dir, files) {
  const lines = [];
  for (const file of [...files].sort()) {
    const path = join(dir, file);
    const info = statSync(path);
    requireThat(info.isFile() && info.size > 0, `Missing or empty package: ${path}`);
    const hash = createHash('sha256');
    for await (const chunk of createReadStream(path)) hash.update(chunk);
    lines.push(`${hash.digest('hex')}  ${file}\n`);
  }
  return lines.join('');
}

// Git Bash puts GNU tar before bsdtar. Keep the same environment for the
// preflight and every nested NSH build, including the motion runtime.
function checkWindowsTar(buildEnv) {
  const tar = configureWindowsTar(buildEnv);
  requireThat(existsSync(tar), `Missing Windows tar: ${tar}`);
  const work = mkdtempSync(join(tmpdir(), 'jbots tar '));
  try {
    const options = { cwd: work, env: buildEnv };
    const archive = join(work, 'probe.crate');
    mkdirSync(join(work, 'source'));
    writeFileSync(join(work, 'source', 'probe.txt'), 'JBots');
    run(tar, ['-czf', archive, 'source'], options);
    run('tar', ['--version'], options);
    run('tar', ['-xf', archive, '--strip-components', '1'], options);
    requireThat(readFileSync(join(work, 'probe.txt'), 'utf8') === 'JBots', 'Windows tar extraction mismatch');
    const zip = join(work, 'portable.zip');
    const dest = join(work, 'extracted');
    mkdirSync(dest);
    run(tar, ['-a', '-cf', zip, '-C', work, 'source'], options);
    run(tar, ['-xf', zip, '-C', dest, 'source/probe.txt'], options);
    requireThat(readFileSync(join(dest, 'source', 'probe.txt'), 'utf8') === 'JBots', 'Windows ZIP mismatch');
    console.log('Windows tar and ZIP round trips passed');
    return tar;
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

async function packageDesktop() {
  const name = env.JBOTS_PLATFORM;
  requireThat(Object.hasOwn(hosts, name), `Unsupported desktop platform: ${name}`);
  const { platform, arch, files } = platformInfo(name);
  requireThat(process.platform === platform && process.arch === arch, `Expected native ${platform}/${arch} runner`);
  const linux = platform === 'linux';
  const { desktop, steps } = plan([linux ? 'linux' : 'desktop', '--profile', profile]);
  requireThat(desktop.fileStem === 'JBots' && desktop.bundleId === 'com.jbots.desktop', 'Unexpected desktop product identity');
  const buildEnv = { ...env, OPENBITFUN_PARALLEL_CARGO: '0' };
  const windowsTar = platform === 'win32' ? checkWindowsTar(buildEnv) : null;
  delete buildEnv.OPENBITFUN_PREBUILT_UI; // Upstream prebuilt UI must never be reused for JBots.
  if (linux) {
    // Do not change the local build entry point or retry a failed local systemd scope.
    // The disposable runner provides isolation; these are build concurrency controls, not hard quotas.
    requireThat(env.GITHUB_ACTIONS === 'true' && env.JBOTS_CI_RUNNER_ENVIRONMENT === 'github-hosted',
      'The systemd-free Linux packaging path is only for GitHub-hosted Actions runners');
    for (const key of ['CARGO_MAKEFLAGS', 'MAKEFLAGS', 'MFLAGS']) delete buildEnv[key];
    Object.assign(buildEnv, { CARGO_BUILD_JOBS: '1', CMAKE_BUILD_PARALLEL_LEVEL: '1',
      DPKG_DEB_THREADS_MAX: '2', UV_THREADPOOL_SIZE: '2', RAYON_NUM_THREADS: '2',
      RUSTFLAGS: '-C link-arg=-fuse-ld=lld' });
  }
  for (const [script, ...args] of steps) {
    if (linux && script === 'scripts/jbots/package-linux.sh') {
      run('bash', ['-c', `mksquashfs() { command mksquashfs "$@" -processors 2; }
export -f mksquashfs
exec bash "$@"`, 'jbots-ci-package', script, ...args], { env: buildEnv });
    } else {
      run(process.execPath, [script, ...args], { env: buildEnv });
    }
  }

  mkdirSync(stage, { recursive: true });
  if (linux) {
    const app = join(desktop.output, 'linux', desktop.fileStem);
    // The Linux packager compares both extracted payloads against this directory.
    for (const file of ['openbitfun-nsh', 'libopenbitfun_desktop_lib.so']) verifyElf(join(app, file));
    verifyElf(join('dist/jbots', files[0]));
    requireThat(capture('dpkg-deb', '-f', join('dist/jbots', files[1]), 'Architecture') === 'amd64', 'Expected amd64 DEB');
    for (const file of files) copyFileSync(join('dist/jbots', file), join(stage, file));
  } else if (platform === 'win32') {
    const installer = join(desktop.output, files[0]);
    // Inno's bootstrapper can be x86 even when it wraps an x64-only app.
    verifyPe(installer, [0x014c, 0x8664]);
    const app = join(desktop.output, 'windows', desktop.fileStem);
    // The existing installer wraps this same directory with Inno's x64compatible mode.
    const binaries = [`${desktop.binaryName}.exe`, 'openbitfun_desktop_lib.dll'];
    copyFileSync(installer, join(stage, files[0]));
    const tar = windowsTar;
    const zip = join(stage, files[1]);
    run(tar, ['-a', '-cf', zip, '-C', dirname(app), basename(app)]);
    const scratch = mkdtempSync(join(tmpdir(), 'jbots-zip-'));
    try {
      const entries = binaries.map(file => `${desktop.fileStem}/${file}`);
      run(tar, ['-xf', zip, '-C', scratch, ...entries]);
      for (const entry of entries) verifyPe(join(scratch, entry), [0x8664]);
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  } else {
    const dmg = join(desktop.output, files[0]);
    const mount = mkdtempSync(join(tmpdir(), 'jbots-dmg-'));
    try {
      run('hdiutil', ['attach', '-readonly', '-nobrowse', '-mountpoint', mount, dmg]);
      try {
        const contents = join(mount, `${desktop.displayName}.app`, 'Contents');
        requireThat(capture('/usr/libexec/PlistBuddy', '-c', 'Print :CFBundleIdentifier', join(contents, 'Info.plist')) === desktop.bundleId,
          'Unexpected bundle ID in DMG');
        for (const file of [`MacOS/${desktop.fileStem}`, 'Frameworks/libopenbitfun_desktop_lib.dylib']) {
          const machine = arch === 'x64' ? 'x86_64' : 'arm64';
          requireThat(capture('lipo', '-archs', join(contents, file)) === machine, `Expected ${machine} Mach-O: ${file}`);
        }
      } finally {
        run('hdiutil', ['detach', mount]);
      }
    } finally {
      // Refuse recursive cleanup: never remove files from a still-mounted image.
      if (existsSync(mount)) rmdirSync(mount);
    }
    copyFileSync(dmg, join(stage, files[0]));
  }
  writeFileSync(join(stage, manifest), await checksums(stage, files));
}

async function collect() {
  const out = resolve('jbots-release');
  mkdirSync(out);
  const allFiles = [];
  for (const name of Object.keys(hosts)) {
    const dir = join('jbots-artifacts', `jbots-desktop-${version}-${name}`);
    const { files } = platformInfo(name);
    requireThat(readdirSync(dir).sort().join('\n') === [...files, manifest].sort().join('\n'),
      `Unexpected artifact contents: ${dir}`);
    requireThat(readFileSync(join(dir, manifest), 'utf8') === await checksums(dir, files), `Checksum mismatch: ${dir}`);
    for (const file of files) copyFileSync(join(dir, file), join(out, file));
    allFiles.push(...files);
  }
  writeFileSync(join(out, manifest), await checksums(out, allFiles));
}

requireThat(typeof version === 'string' && /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(version),
  'Desktop CI requires a MAJOR.MINOR.PATCH package.json version');
switch (process.argv[2]) {
  case 'prepare': {
    const windowsOnly = env.GITHUB_EVENT_NAME === 'push' && /^([0-9a-f]{40})$/.test(env.GITHUB_SHA ?? '')
      && env.GITHUB_REF === `refs/tags/jbots-build-windows-${env.GITHUB_SHA.slice(0, 12)}`;
    if (env.GITHUB_EVENT_NAME === 'push') {
      requireThat(env.GITHUB_REF === `refs/tags/jbots-v${version}` || windowsOnly || env.GITHUB_REF === `refs/tags/jbots-build-${env.GITHUB_SHA?.slice(0, 12)}`, `Expected version tag jbots-v${version}`);
    } else {
      requireThat(env.GITHUB_EVENT_NAME === 'workflow_dispatch', 'Unexpected desktop CI event');
    }
    const matrix = platforms.filter(({ name }) => Object.hasOwn(hosts, name)).map(({ name, os, target }) => ({ name, os, target }));
    requireThat(matrix.length === Object.keys(hosts).length && new Set(matrix.map(row => row.name)).size === matrix.length,
      'Incomplete desktop runner matrix');
    const selected = windowsOnly ? matrix.filter(row => row.name === 'windows-x64') : matrix;
    requireThat(!windowsOnly || selected.length === 1, 'Expected exactly one Windows runner');
    appendFileSync(env.GITHUB_OUTPUT, `version=${version}\ncommit=${capture('git', 'rev-parse', 'HEAD')}\nmatrix=${JSON.stringify(selected)}\n`);
    break;
  }
  case 'package':
  case 'collect':
    requireThat(env.JBOTS_VERSION === version, 'Desktop CI version does not match the checked-out source');
    if (process.argv[2] === 'package') await packageDesktop();
    else await collect();
    break;
  default:
    throw new Error('Usage: ci-desktop.mjs prepare|package|collect');
}
