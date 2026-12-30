import assert from 'node:assert/strict';
import fs from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';
import { makeReleaseArchives } from './release-fixture.mjs';
import { rustdeskPackageFiles, WINDOWS_SERVICE } from '../remote-desktop-package.mjs';
import { tmpdir } from 'node:os';
import test from 'node:test';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const read = (relativePath) =>
  fs.readFileSync(path.join(repoRoot, relativePath), 'utf8');

for (const packageScript of [
  'scripts/cli/package-unix.sh',
  'scripts/cli/package-windows.ps1',
]) {
  const content = read(packageScript);
  assert.match(content, /src[\\/]apps[\\/]cli[\\/]README\.md/);
  assert.match(content, /PROJECT-README\.md/);
  assert.match(content, /THIRD_PARTY_NOTICES\.md/);
  assert.match(content, /models-dev\.LICENSE\.txt/);
  assert.match(content, /models-dev\.provenance\.json/);
  assert.match(content, /extension-host/);
  assert.match(content, /resources[\\/]ext-host/);
  assert.match(content, /extension-host\.js/);
  assert.match(content, /stage-remote-desktop\.mjs/);
  assert.match(content, /stage-remote-desktop\.mjs[^\n]+--verify[^\n]+--probe/);
  assert.match(content, /openbitfun-rustdesk/);
}

for (const workflow of [
  '.github/workflows/cli-package.yml',
  '.github/workflows/cli-package-manual.yml',
  '.github/workflows/linux-binaries.yml',
  '.github/workflows/nightly-artifacts.yml',
]) {
  const content = read(workflow);
  assert.doesNotMatch(content, /openbitfun-rd-stream|libglass_gst\.so/);
  assert.match(content, /oven-sh\/setup-bun@v2/);
  if (content.includes('build-shared-ui.mjs')) {
    const shared = read('scripts/ci/build-shared-ui.mjs');
    assert.match(shared, /extension-host/);
    assert.match(shared, /buildDesktopWebUiAsync/);
    continue;
  }
  assert.match(content, /plugin Host resources/);
  assert.match(content, /plugin-host:prepare|extension-host/);
  assert.match(content, /build-cli-web-ui\.mjs/);
}

for (const workflow of [
  '.github/workflows/cli-package.yml',
  '.github/workflows/cli-package-manual.yml',
]) {
  const content = read(workflow);
  assert.match(content, /target-feature=\+crt-static/);
  assert.match(content, /scripts\/cli\/test-install-unix\.sh/);
  assert.match(content, /scripts\/cli\/test-install-windows\.ps1/);
}

const releaseWorkflow = read('.github/workflows/cli-package.yml');
assert.match(read('scripts/cli/notify-homebrew.sh'), /primary_binary:\s*"openbitfun"/);
assert.doesNotMatch(releaseWorkflow, /deprecated_binary|deprecated:\s*true/);
assert.match(releaseWorkflow, /post-publication/i);
assert.doesNotMatch(releaseWorkflow, /Homebrew release gate/i);
assert.match(releaseWorkflow, /scripts\/cli\/prepare-release\.sh/);
assert.match(read('scripts/cli/prepare-release.sh'), /--require-signatures --require-remote-desktop/);
assert.match(releaseWorkflow, /scripts\/cli\/verify-release\.sh/);
assert.match(releaseWorkflow, /cli-binaries-v1\.json/);
assert.match(releaseWorkflow, /linux-binaries-v1\.json/);
assert.match(releaseWorkflow, /cli-release-assets\/OpenBitFun-CLI-\*/);
assert.match(releaseWorkflow, /generate-release-downloads\.mjs/);

const desktopReleaseWorkflow = read('.github/workflows/desktop-package.yml');
assert.match(desktopReleaseWorkflow, /uses: \.\/\.github\/workflows\/cli-package\.yml/);
assert.doesNotMatch(desktopReleaseWorkflow, /gh workflow run cli-package\.yml/);
assert.doesNotMatch(releaseWorkflow, /^  release:/m);
assert.match(releaseWorkflow, /scripts\/set-build-version\.mjs/);
assert.match(releaseWorkflow, /inputs\.prebuilt_web_ui_artifact/);

test('the staged CLI RustDesk sidecar unit includes binary and AGPL-3.0 notices and refuses a partial archive', t => {
  const root = fs.mkdtempSync(path.join(tmpdir(), 'openbitfun CLI media '));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const stage = path.join(repoRoot, 'scripts/cli/stage-remote-desktop.mjs');
  const dest = path.join(root, 'resources/openbitfun-rustdesk');
  const binary = process.platform === 'win32' ? 'openbitfun-rustdesk.exe' : 'openbitfun-rustdesk';
  const run = source => spawnSync(process.execPath, [stage, source, dest], { encoding: 'utf8', windowsHide: true });
  // The layout of a release directory: Cargo outputs next to a provisioned sidecar.
  const provisioned = path.join(root, 'rustdesk');
  fs.mkdirSync(provisioned);
  for (const [file, content] of [[binary, 'rustdesk'], ['LICENCE', 'AGPL-3.0'], ['NOTICES.txt', 'bobleer/rustdesk']]) {
    fs.writeFileSync(path.join(provisioned, file), content);
  }
  if (process.platform === 'win32') fs.writeFileSync(path.join(root, WINDOWS_SERVICE), 'service');
  if (process.platform !== 'win32') {
    fs.mkdirSync(path.join(provisioned, 'lib'), { recursive: true });
    fs.writeFileSync(path.join(provisioned, 'lib/libpulse.so.0'), 'fake-so');
  }
  const result = run(root);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(run('--verify').status, 0);
  const compare = () => spawnSync(process.execPath, [stage, '--verify', dest, '--source', root], { encoding: 'utf8', windowsHide: true });
  assert.equal(compare().status, 0, compare().stderr);
  fs.writeFileSync(path.join(dest, 'NOTICES.txt'), 'another release');
  assert.match(compare().stderr, /differs from its source: NOTICES\.txt/);
  if (process.platform !== 'win32') {
    assert.equal(fs.readFileSync(path.join(dest, 'lib/libpulse.so.0'), 'utf8'), 'fake-so');
  }
  for (const file of rustdeskPackageFiles()) {
    fs.rmSync(path.join(dest, file));
    const failure = run('--verify');
    assert.notEqual(failure.status, 0);
    assert.ok(failure.stderr.includes(path.basename(file)), failure.stderr);
    assert.equal(run(root).status, 0);
  }
});

test('the Windows CLI unit carries the service that hosts the desktop', () => {
  assert.ok(rustdeskPackageFiles(true).includes(WINDOWS_SERVICE));
  assert.ok(!rustdeskPackageFiles(false).includes(WINDOWS_SERVICE));
  for (const file of ['cli-package.yml', 'cli-package-manual.yml', 'nightly-artifacts.yml']) {
    assert.match(read('.github/workflows/' + file), /cargo build[^\n]*--bin openbitfun-rd-service/, file);
  }
});

// `prepare-release.sh` refuses archives without the unit, so every job that
// packages a CLI has to provide the sidecar first.
test('every workflow provisions the sidecar before it packages a CLI', () => {
  const directory = path.join(repoRoot, '.github/workflows');
  let packaged = 0;
  for (const file of fs.readdirSync(directory)) {
    const workflow = fs.readFileSync(path.join(directory, file), 'utf8');
    for (const call of workflow.matchAll(/scripts\/cli\/package-(?:unix\.sh|windows\.ps1) /g)) {
      const job = workflow.slice(workflow.lastIndexOf('\n    steps:', call.index), call.index);
      assert.match(job, /install-remote-desktop\.mjs[\s\S]*--dir "?target\//, file);
      packaged += 1;
    }
  }
  assert.ok(packaged >= 7, 'packaging calls were not found');
});

// The release job inspects all archives on Linux, including the Windows ZIP.
test('release manifests bind every RustDesk sidecar file to its exact platform executable', {
  skip: process.platform === 'win32',
}, t => {
  const root = fs.mkdtempSync(path.join(tmpdir(), 'openbitfun CLI release '));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const version = '2.0.77';
  const expected = makeReleaseArchives(root, version);
  const generate = family => {
    const out = path.join(root, family + '.json');
    const result = spawnSync(process.execPath, [
      path.join(repoRoot, 'scripts/generate-' + family + '-binaries-manifest.mjs'),
      '--assets-dir', root, '--version', version, '--tag', 'release', '--repo', 'test/repo',
      '--require-signatures', '--require-remote-desktop', '--out', out,
    ], { encoding: 'utf8', windowsHide: true });
    assert.equal(result.status, 0, result.stderr);
    return JSON.parse(fs.readFileSync(out)).platforms;
  };
  const platforms = { ...generate('linux'), ...generate('cli') };
  for (const [key, release] of expected) assert.deepEqual(platforms[key].cli.remoteDesktop, release);

  const file = platforms['linux-aarch64'].cli.filename;
  const stem = file.replace(/\.tar\.gz$/, '');
  const notice = path.join(root, stem, 'resources/openbitfun-rustdesk/LICENCE');
  fs.truncateSync(notice);
  execFileSync('tar', ['-czf', file, stem], { cwd: root, windowsHide: true });
  assert.throws(() => generate('linux'), /Missing CLI release file: .*LICENCE/);
});
