import { configureWindowsTar } from './windows/windows-tar.mjs';
import { spawnSync } from 'node:child_process';
import { appendFileSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync,
  openSync, readFileSync, readSync, readdirSync, rmdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { plan } from '../build.mjs';
import { release } from '../release/version.mjs';
import { checksums, collect, hosts, manifest, platformInfo, platforms, version } from '../release/collect.mjs';

const { env } = process;
const stage = resolve('dist/jbots-ci');
const profile = 'release-fast';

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

function rejectRemoteDesktop(app) {
  for (const entry of ['remote-desktop', 'openbitfun-rd-service.exe', 'Contents/Resources/remote-desktop',
    'Contents/Helpers/openbitfun-rustdesk', 'Contents/Helpers/openbitfun-rd.app', 'Contents/Helpers/RustDesk.app']) {
    requireThat(!existsSync(join(app, entry)), `Unexpected remote desktop component: ${entry}`);
  }
}

function verifyMacApp(app, desktop, arch) {
  rejectRemoteDesktop(app);
  const contents = join(app, 'Contents');
  for (const [key, expected] of [['CFBundleIdentifier', desktop.bundleId], ['CFBundleShortVersionString', version], ['CFBundleVersion', version]]) {
    requireThat(capture('/usr/libexec/PlistBuddy', '-c', `Print :${key}`, join(contents, 'Info.plist')) === expected,
      `Unexpected ${key} in ${app}`);
  }
  const machine = arch === 'x64' ? 'x86_64' : 'arm64';
  for (const file of [`MacOS/${desktop.fileStem}`, 'Frameworks/libopenbitfun_desktop_lib.dylib']) {
    requireThat(capture('lipo', '-archs', join(contents, file)) === machine, `Expected ${machine} Mach-O: ${file}`);
  }
  requireThat(existsSync(join(contents, 'Resources/nsh/bundle.nshc')), `Missing NSH bundle in ${app}`);
  run('codesign', ['--verify', '--deep', '--strict', app]);
}

async function packageDesktop() {
  const name = env.JBOTS_PLATFORM;
  requireThat(Object.hasOwn(hosts, name), `Unsupported desktop platform: ${name}`);
  const { platform, arch, files } = platformInfo(name);
  requireThat(process.platform === platform && process.arch === arch, `Expected native ${platform}/${arch} runner`);
  const linux = platform === 'linux';
  const { desktop, steps } = plan([linux ? 'appimage' : 'desktop', '--profile', profile]);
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
      UV_THREADPOOL_SIZE: '2', RAYON_NUM_THREADS: '2',
      RUSTFLAGS: '-C link-arg=-fuse-ld=lld' });
  }
  for (const [script, ...args] of steps) {
    if (linux && basename(script) === 'package-linux.sh') {
      run('bash', ['-c', `mksquashfs() { command mksquashfs "$@" -processors 2; }
export -f mksquashfs
exec bash "$@"`, 'jbots-ci-package', script, ...args], { env: buildEnv });
    } else {
      // The upstream macOS packager builds both outputs from the same signed .app.
      run(process.execPath, [script, ...args, ...(platform === 'darwin' ? ['--updater-archive'] : [])], { env: buildEnv });
    }
  }

  mkdirSync(stage, { recursive: true });
  if (linux) {
    const app = join(desktop.output, 'linux', desktop.fileStem);
    rejectRemoteDesktop(app);
    // The Linux packager compares the extracted AppImage against this directory.
    for (const file of ['openbitfun-nsh', 'libopenbitfun_desktop_lib.so']) verifyElf(join(app, file));
    verifyElf(join('dist/jbots', files[0]));
    for (const file of files) copyFileSync(join('dist/jbots', file), join(stage, file));
  } else if (platform === 'win32') {
    const installer = join(desktop.output, files[0]);
    // Inno's bootstrapper can be x86 even when it wraps an x64-only app.
    verifyPe(installer, [0x014c, 0x8664]);
    const app = join(desktop.output, 'windows', desktop.fileStem);
    rejectRemoteDesktop(app);
    // The existing installer wraps this same directory with Inno's x64compatible mode.
    const binaries = [`${desktop.binaryName}.exe`, 'openbitfun_desktop_lib.dll'];
    copyFileSync(installer, join(stage, files[0]));
    const tar = windowsTar;
    const zip = join(stage, files[1]);
    run(tar, ['-a', '-cf', zip, '-C', dirname(app), basename(app)]);
    const scratch = mkdtempSync(join(tmpdir(), 'jbots-zip-'));
    try {
      const entries = binaries.map(file => `${desktop.fileStem}/${file}`);
      const info = `${desktop.fileStem}/openbitfun-package.json`;
      run(tar, ['-xf', zip, '-C', scratch, ...entries, info]);
      const pkg = JSON.parse(readFileSync(join(scratch, info), 'utf8'));
      requireThat(pkg.version === version && pkg.bundleId === desktop.bundleId && pkg.assemblyDigest === desktop.assemblyDigest,
        'Unexpected JBots version or product identity in portable ZIP');
      for (const entry of entries) verifyPe(join(scratch, entry), [0x8664]);
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
  } else {
    const [dmg, archive] = files.map(file => join(desktop.output, file));
    const appName = 'JBots.app';
    run('hdiutil', ['verify', dmg]);
    run('gzip', ['-t', archive]);
    const entries = capture('tar', '-tzf', archive).split('\n').map(entry => entry.replace(/\/$/, ''));
    requireThat(entries.includes(appName) && entries.every(entry =>
      (entry === appName || entry.startsWith(`${appName}/`)) && !entry.split('/').includes('..')),
      `Expected a single ${appName} archive root: ${archive}`);

    const scratch = mkdtempSync(join(tmpdir(), 'jbots-updater-'));
    try {
      run('tar', ['-xzf', archive, '-C', scratch]);
      const roots = readdirSync(scratch, { withFileTypes: true });
      requireThat(roots.length === 1 && roots[0].name === appName && roots[0].isDirectory(),
        `Unexpected extracted archive layout: ${archive}`);
      const extracted = join(scratch, appName);
      verifyMacApp(extracted, desktop, arch);
      const mount = mkdtempSync(join(tmpdir(), 'jbots-dmg-'));
      try {
        run('hdiutil', ['attach', '-readonly', '-nobrowse', '-mountpoint', mount, dmg]);
        try {
          const mounted = join(mount, appName);
          verifyMacApp(mounted, desktop, arch);
          run('diff', ['-qr', mounted, extracted]);
        } finally {
          run('hdiutil', ['detach', mount]);
        }
      } finally {
        // Refuse recursive cleanup: never remove files from a still-mounted image.
        if (existsSync(mount)) rmdirSync(mount);
      }
    } finally {
      rmSync(scratch, { recursive: true, force: true });
    }
    for (const file of files) copyFileSync(join(desktop.output, file), join(stage, file));
  }
  writeFileSync(join(stage, manifest), await checksums(stage, files));
}

switch (process.argv[2]) {
  case 'prepare': {
    const commit = capture('git', 'rev-parse', 'HEAD');
    requireThat(env.GITHUB_SHA === commit, 'Desktop checkout does not match the workflow commit');
    let platform = env.JBOTS_PLATFORM || 'all';
    if (env.GITHUB_EVENT_NAME === 'push' && env.GITHUB_REF === 'refs/heads/develop') {
      requireThat(env.GITHUB_WORKFLOW === 'JBots Build All' && platform === 'all', 'Expected the full build workflow');
    } else if (env.GITHUB_EVENT_NAME === 'push') {
      const short = commit.slice(0, 12);
      const windowsOnly = env.GITHUB_REF === `refs/tags/jbots-build-windows-${short}`;
      requireThat(windowsOnly || env.GITHUB_REF === `refs/tags/jbots-build-${short}` ||
        [version, release.version].some(v => env.GITHUB_REF === `refs/tags/jbots-v${v}`), 'Unexpected desktop CI tag');
      platform = windowsOnly ? 'windows-x64' : 'all';
    } else {
      // Called workflows inherit the caller's event, including workflow_dispatch.
      requireThat(['workflow_dispatch', 'workflow_call'].includes(env.GITHUB_EVENT_NAME) &&
        env.GITHUB_REF === 'refs/heads/develop', 'Expected a desktop build on develop');
    }
    const matrix = platforms.filter(({ name }) => Object.hasOwn(hosts, name)).map(({ name, os, target }) => ({ name, os, target }));
    requireThat(matrix.length === Object.keys(hosts).length && new Set(matrix.map(row => row.name)).size === matrix.length,
      'Incomplete desktop runner matrix');
    const selected = platform === 'all' ? matrix : matrix.filter(row => row.name === platform);
    requireThat(selected.length > 0, `Unsupported desktop platform: ${platform}`);
    appendFileSync(env.GITHUB_OUTPUT, `version=${version}\ncommit=${commit}\nmatrix=${JSON.stringify(selected)}\n`);
    break;
  }
  case 'package':
  case 'collect':
    requireThat(env.JBOTS_VERSION === version, 'Desktop CI version does not match the checked-out source');
    if (process.argv[2] === 'package') await packageDesktop();
    else await collect(resolve('jbots-release'));
    break;
  default:
    throw new Error('Usage: ci-desktop.mjs prepare|package|collect');
}
