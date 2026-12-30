import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import {
  defaultRemoteDesktopDir,
  ensureRemoteDesktop,
  installRustDesk,
  remoteDesktopTargetDir,
  RUSTDESK_ASSETS,
  RUSTDESK_VERSION,
  targetTripleToPlatformArch,
} from './install-remote-desktop.mjs';

test('openbitfun-rustdesk assets cover all 6 desktop targets', () => {
  const targets = [
    'darwin-arm64',
    'darwin-x64',
    'win32-x64',
    'win32-arm64',
    'linux-x64',
    'linux-arm64',
  ];
  for (const key of targets) {
    assert.ok(RUSTDESK_ASSETS[key], `missing openbitfun-rustdesk asset for ${key}`);
    assert.match(RUSTDESK_ASSETS[key].asset, /^openbitfun-rustdesk-/);
    assert.match(RUSTDESK_ASSETS[key].sha256 ?? '', /^[0-9a-f]{64}$/, `missing pinned sha256 for ${key}`);
  }
});

test('ensureRemoteDesktop skips in CI postinstall, when opted out, or on unsupported platforms', async () => {
  let called = 0;
  const noop = async () => {
    called += 1;
    return { installed: true };
  };

  assert.deepEqual(
    await ensureRemoteDesktop({
      env: { OPENBITFUN_SKIP_REMOTE_DESKTOP_INSTALL: '1' },
      postinstall: true,
      installRustDeskFn: noop,
    }),
    { skipped: true, reason: 'env' },
  );
  assert.deepEqual(
    await ensureRemoteDesktop({
      env: { CI: 'true' },
      postinstall: true,
      installRustDeskFn: noop,
    }),
    { skipped: true, reason: 'ci' },
  );
  assert.deepEqual(
    await ensureRemoteDesktop({
      env: {},
      platform: 'freebsd',
      arch: 'x64',
      postinstall: true,
      installRustDeskFn: noop,
    }),
    { skipped: true, reason: 'unsupported-platform' },
  );
  assert.deepEqual(
    await ensureRemoteDesktop({ env: {}, platform: 'linux', arch: 'x64', postinstall: true, installRustDeskFn: noop }),
    { skipped: true, reason: 'jbots' },
  );
  assert.equal(called, 0);
});

test('installRustDesk reuses matching installed version without downloading', async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-rd-test-'));
  try {
    const rdDir = path.join(dir, 'rustdesk');
    const rdBin = path.join(rdDir, 'openbitfun-rustdesk');
    mkdirSync(rdDir, { recursive: true });
    writeFileSync(rdBin, 'fake-rustdesk');
    writeFileSync(path.join(rdDir, 'LICENCE'), 'AGPL-3.0');
    writeFileSync(path.join(rdDir, 'NOTICES.txt'), 'bobleer/rustdesk');
    writeFileSync(path.join(rdDir, '.version'), `${RUSTDESK_VERSION}\n`);

    const failDownload = async () => {
      throw new Error('should not download');
    };
    const r = await installRustDesk({
      dir,
      platform: 'darwin',
      arch: 'arm64',
      downloadFn: failDownload,
    });
    assert.equal(r.installed, false);
    assert.equal(r.binary, rdBin);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('installRustDesk stages local OPENBITFUN_RUSTDESK_BIN with AGPL notices', async () => {
  const work = mkdtempSync(path.join(tmpdir(), 'openbitfun-rd-local-'));
  try {
    const srcBin = path.join(work, 'openbitfun-rustdesk');
    writeFileSync(srcBin, 'local-rustdesk-binary');
    const dir = path.join(work, 'install');
    const res = await installRustDesk({
      dir,
      platform: 'darwin',
      arch: 'arm64',
      env: { OPENBITFUN_RUSTDESK_BIN: srcBin },
    });
    assert.equal(res.installed, true);
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'openbitfun-rustdesk')));
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'LICENCE')));
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'NOTICES.txt')));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});

test('installRustDesk rejects SHA-256 checksum mismatches before touching install dir', async () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-rd-badsha-'));
  try {
    await assert.rejects(
      () =>
        installRustDesk({
          dir,
          platform: 'linux',
          arch: 'x64',
          sha256: 'a'.repeat(64),
          downloadFn: async (_url, file) => writeFileSync(file, 'corrupted-payload'),
        }),
      /Checksum mismatch/,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('targetTripleToPlatformArch and remoteDesktopTargetDir map all release triples and isolate cross-targets', async () => {
  assert.deepEqual(targetTripleToPlatformArch('aarch64-apple-darwin'), { platform: 'darwin', arch: 'arm64' });
  assert.deepEqual(targetTripleToPlatformArch('x86_64-apple-darwin'), { platform: 'darwin', arch: 'x64' });
  assert.deepEqual(targetTripleToPlatformArch('x86_64-pc-windows-msvc'), { platform: 'win32', arch: 'x64' });
  assert.deepEqual(targetTripleToPlatformArch('aarch64-pc-windows-msvc'), { platform: 'win32', arch: 'arm64' });
  assert.deepEqual(targetTripleToPlatformArch('x86_64-unknown-linux-gnu'), { platform: 'linux', arch: 'x64' });
  assert.deepEqual(targetTripleToPlatformArch('aarch64-unknown-linux-gnu'), { platform: 'linux', arch: 'arm64' });
  assert.throws(() => targetTripleToPlatformArch('riscv64-unknown-none'), /Unsupported remote desktop target triple/);

  const hostDir = remoteDesktopTargetDir({
    target: 'aarch64-apple-darwin',
    env: {},
    hostPlatform: 'darwin',
    hostArch: 'arm64',
  });
  assert.equal(hostDir, defaultRemoteDesktopDir({}));

  const crossDir = remoteDesktopTargetDir({
    target: 'x86_64-apple-darwin',
    env: {},
    hostPlatform: 'darwin',
    hostArch: 'arm64',
  });
  assert.match(crossDir, /remote-desktop-targets[\\/]darwin-x64$/);

  const seen = [];
  await ensureRemoteDesktop({
    target: 'x86_64-pc-windows-msvc',
    env: {},
    installRustDeskFn: async opts => {
      seen.push(['rustdesk', opts.platform, opts.arch]);
      return { installed: false };
    },
  });
  assert.deepEqual(seen, [['rustdesk', 'win32', 'x64']]);
});

test('installRustDesk extracts nested openbitfun-rustdesk/ archive with AGPL notices and native client', async () => {
  const work = mkdtempSync(path.join(tmpdir(), 'openbitfun-rd-archive-'));
  try {
    const srcRoot = path.join(work, 'src', 'openbitfun-rustdesk');
    const clientMacOsDir = path.join(srcRoot, 'client', 'openbitfun-rd.app', 'Contents', 'MacOS');
    mkdirSync(clientMacOsDir, { recursive: true });
    writeFileSync(path.join(srcRoot, 'openbitfun-rustdesk'), '#!/bin/sh\necho ok\n');
    writeFileSync(path.join(clientMacOsDir, 'openbitfun-rd'), '#!/bin/sh\necho client\n');
    writeFileSync(path.join(srcRoot, 'LICENCE'), 'AGPL-3.0');
    writeFileSync(path.join(srcRoot, 'NOTICES.txt'), 'https://github.com/bobleer/rustdesk');
    const archive = path.join(work, 'openbitfun-rustdesk-darwin-arm64.tar.gz');
    execFileSync('tar', ['-czf', archive, '-C', path.join(work, 'src'), 'openbitfun-rustdesk'], {
      windowsHide: true,
    });
    const sha256 = createHash('sha256').update(readFileSync(archive)).digest('hex');
    const dir = path.join(work, 'install');
    const res = await installRustDesk({
      dir,
      platform: 'darwin',
      arch: 'arm64',
      sha256,
      downloadFn: async (_url, dest) => writeFileSync(dest, readFileSync(archive)),
    });
    assert.equal(res.installed, true);
    assert.equal(res.binary, path.join(dir, 'rustdesk', 'openbitfun-rustdesk'));
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'client', 'openbitfun-rd.app', 'Contents', 'MacOS', 'openbitfun-rd')));
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'LICENCE')));
    assert.ok(existsSync(path.join(dir, 'rustdesk', 'NOTICES.txt')));
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
