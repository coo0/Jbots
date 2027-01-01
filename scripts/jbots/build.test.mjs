import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { plan } from './build.mjs';
import { buildEnvironment, scopeArgs, stepCommand, verifyScope } from './limits.mjs';
import { backendEnv, parseArgs, resolvePackageProduct } from '../desktop-nsh-package-common.mjs';
import { selectedCliPlan } from '../cli-product.mjs';
import { projectNshAppJson } from '../product-customization/projections.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
test('默认产品与 JBots 交替解析时桌面身份和产物隔离', () => {
  const original = resolvePackageProduct();
  const build = plan(['desktop', '--profile', 'release-fast']);
  const options = parseArgs(build.steps[0].slice(1));
  const selected = resolvePackageProduct(options);
  assert.equal(options.profile, 'release-fast');
  assert.equal(original.outDir, join(root, 'target/desktop-nsh'));
  assert.equal(original.identity.productId, 'openbitfun');
  assert.equal(selected.outDir, build.desktop.output);
  assert.notEqual(selected.outDir, original.outDir);
  assert.equal(selected.productEnv.OPENBITFUN_HIDDEN_DATA_DIRECTORY, '.jbots');
  assert.equal(selected.productEnv.CARGO_TARGET_DIR, build.desktop.cargo);
  assert.deepEqual(projectNshAppJson({}, selected.identity), { id: 'com.jbots.desktop', name: 'JBots', window: { title: 'JBots' } });
  assert.equal(projectNshAppJson({}, selected.identity, 'linux').singleInstance, true);
  assert.equal(projectNshAppJson({}, original.identity, 'linux').singleInstance, undefined);
  assert.equal(projectNshAppJson({}, selected.identity, 'darwin').singleInstance, undefined);
  assert.equal(projectNshAppJson({}, selected.identity, 'win32').singleInstance, undefined);
  assert.deepEqual(resolvePackageProduct().identity, original.identity);
});
test('命令行先准备插件再使用同一份产品定义', () => {
  const { desktop, cli, steps } = plan(['cli']);
  assert.deepEqual(steps[0], ['scripts/prepare-plugin-host.mjs']);
  const previous = process.env.OPENBITFUN_CLI_WEB_UI_DIR;
  process.env.OPENBITFUN_CLI_WEB_UI_DIR = '/upstream/web';
  let selected;
  try {
    selected = selectedCliPlan(steps[1].slice(2), 'build');
    assert.equal(selected.environment.OPENBITFUN_CLI_WEB_UI_DIR, undefined);
    assert.equal(selectedCliPlan(steps[1].slice(2), 'dev').environment.OPENBITFUN_CLI_WEB_UI_DIR, undefined);
  } finally {
    if (previous === undefined) delete process.env.OPENBITFUN_CLI_WEB_UI_DIR;
    else process.env.OPENBITFUN_CLI_WEB_UI_DIR = previous;
  }
  assert.equal(selected.environment.OPENBITFUN_PRODUCT_ID, 'jbots');
  assert.equal(selected.stagedBinaryPath, cli.output);
  assert.equal(cli.binaryName, 'jbots');
  assert.notEqual(cli.cargo, desktop.cargo);
});
test('检查不执行构建，拒绝更换产品和复用旧产物', () => {
  assert.deepEqual(plan(['check']).steps, []);
  for (const args of [['desktop','--skip-build'], ['desktop','--product-config','products/openbitfun/product.jsonc'], ['cli','--product-config=x'], ['desktop','--profile','other']]) {
    assert.throws(() => plan(args), /用法/);
  }
});

test('发行归集仅执行校验收集步骤，不编译、不发布、不接受额外参数', () => {
  assert.deepEqual(plan(['release', 'collect']).steps, [['scripts/jbots/release/collect.mjs']]);
  for (const args of [[], ['publish'], ['collect', '--skip-check'], ['collect', '--profile', 'release']]) {
    assert.throws(() => plan(['release', ...args]), /用法/);
  }
});

test('三端构建可独立调用或复用，不能直接写入发行草稿', () => {
  const workflows = join(root, '.github/workflows');
  assert.ok(!existsSync(join(workflows, 'jbots-desktop-draft.yml')));
  for (const name of ['desktop', 'android', 'fnos']) {
    const source = readFileSync(join(workflows, `jbots-${name}.yml`), 'utf8');
    for (const trigger of ['workflow_call', 'workflow_dispatch', 'push']) {
      assert.match(source, new RegExp(`^  ${trigger}:`, 'm'));
    }
    assert.match(source, /^  contents: read$/m);
    assert.doesNotMatch(source, /contents: write|gh release|uploads\.github\.com|github\.run_number/);
    if (name !== 'android') assert.match(source, /overwrite: true/);
    if (name === 'desktop') {
      assert.ok(source.includes('name: Package (${{ matrix.platform.name }})'));
      assert.match(source, /node scripts\/jbots\/ci-desktop\.mjs package/);
    }
    if (name === 'fnos') {
      assert.match(source, /name: Package fnOS$/m);
      assert.match(source, /bash scripts\/jbots\/package-fnos\.sh/);
    }
    if (name === 'android') {
      const [build, sign] = source.split('\n  sign:\n');
      assert.match(sign, /name: Sign Android$/m);
      assert.match(build, /node scripts\/jbots\/android\.mjs --stage-ci/);
      assert.doesNotMatch(build, /secrets\.|jbots-android-signing/);
      assert.match(sign, /environment: jbots-android-signing/);
      assert.doesNotMatch(sign, /actions\/checkout/);
      assert.match(sign, /needs\.package\.outputs\.candidate/);
    }
  }
});

test('桌面支持完整矩阵与定向补包，拒绝未知平台、错误分支和提交', t => {
  const dir = mkdtempSync(join(tmpdir(), 'jbots matrix '));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const output = join(dir, 'output');
  const git = spawnSync('git', ['rev-parse', 'HEAD'], { cwd: root, windowsHide: true, encoding: 'utf8' });
  assert.equal(git.status, 0, git.stderr);
  const sha = git.stdout.trim();
  function prepare(platform, event = 'workflow_dispatch', ref = 'refs/heads/develop', commit = sha) {
    writeFileSync(output, '');
    const result = spawnSync(process.execPath, ['scripts/jbots/ci-desktop.mjs', 'prepare'], {
      cwd: root, windowsHide: true, encoding: 'utf8', env: { ...process.env, GITHUB_OUTPUT: output,
        GITHUB_WORKFLOW: 'JBots Build All', GITHUB_EVENT_NAME: event, GITHUB_SHA: commit, GITHUB_REF: ref, JBOTS_PLATFORM: platform },
    });
    if (result.status !== 0) throw new Error(result.stderr);
    const plan = readFileSync(output, 'utf8');
    assert.match(plan, new RegExp(`^commit=${sha}$`, 'm'));
    return JSON.parse(plan.match(/^matrix=(.+)$/m)[1]).map(row => row.name).sort();
  }
  const platforms = ['linux-x64', 'macos-arm64', 'macos-x64', 'windows-x64'];
  for (const platform of platforms) assert.deepEqual(prepare(platform), [platform]);
  assert.deepEqual(prepare('all', 'workflow_call'), platforms);
  assert.deepEqual(prepare('all', 'push'), platforms);
  assert.throws(() => prepare('linux-x64', 'push'), /full build workflow/);
  assert.deepEqual(prepare('', 'push', `refs/tags/jbots-build-${sha.slice(0, 12)}`), platforms);
  assert.deepEqual(prepare('', 'push', `refs/tags/jbots-build-windows-${sha.slice(0, 12)}`), ['windows-x64']);
  assert.throws(() => prepare('linux-arm64'), /Unsupported desktop platform/);
  assert.throws(() => prepare('all', 'workflow_dispatch', 'refs/heads/other'), /develop/);
  assert.throws(() => prepare('all', 'push', 'refs/tags/jbots-build-fake'), /Unexpected desktop CI tag/);
  assert.throws(() => prepare('all', 'workflow_dispatch', 'refs/heads/develop', '0'.repeat(40)), /workflow commit/);
});

test('原生启动器和后端使用同一份品牌，默认构建不注入覆盖', () => {
  const { identity, productEnv } = resolvePackageProduct(parseArgs(plan(['desktop']).steps[0].slice(1)));
  assert.equal(productEnv.OPENBITFUN_PRODUCT_DISPLAY_NAME, identity.displayName);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_BUNDLE_ID, identity.bundleId);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_ICON_PNG, identity.icons.linux);
  const options = parseArgs(plan(['desktop']).steps[0].slice(1));
  const trayFor = target => resolvePackageProduct({ ...options, target }).productEnv.OPENBITFUN_PRODUCT_TRAY_PNG;
  const color = join(root, 'products/jbots/icons/tray-linux.png');
  const template = join(root, 'products/jbots/icons/tray.png');
  assert.equal(productEnv.OPENBITFUN_PRODUCT_MARK_PNG, color);
  assert.equal(resolvePackageProduct({ ...options, target: 'aarch64-apple-darwin' }).productEnv.OPENBITFUN_PRODUCT_MARK_PNG, color);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_TRAY_PNG, process.platform === 'linux' ? color : template);
  assert.equal(trayFor('x86_64-unknown-linux-gnu'), color);
  assert.equal(trayFor('aarch64-apple-darwin'), template);
  assert.equal(trayFor('x86_64-pc-windows-msvc'), template);
  assert.deepEqual(resolvePackageProduct().productEnv, {});
});

import { readServiceEnvironment, serviceEnvironment } from './services.mjs';

const injectedCatalog = {
  JBOTS_CATALOG_URL: 'https://injected.invalid/preview.json', JBOTS_CATALOG_PUBKEY: 'injected',
};

test('桌面后端 Cargo 使用产品投影覆盖调用者目录配置', () => {
  const options = parseArgs(plan(['desktop']).steps[0].slice(1));
  const { productEnv } = resolvePackageProduct(options);
  const expected = readServiceEnvironment(root);
  const env = backendEnv(productEnv, {
    ...injectedCatalog, TAURI_UPDATER_PUBKEY: 'upstream', OPENBITFUN_NATIVE_UPDATER_PUBKEY: 'upstream',
  });
  assert.equal(env.TAURI_UPDATER_PUBKEY, undefined);
  assert.equal(env.OPENBITFUN_NATIVE_UPDATER_PUBKEY, undefined);
  for (const key of Object.keys(injectedCatalog)) {
    assert.equal(env[key], expected[key]);
    assert.notEqual(env[key], injectedCatalog[key]);
  }
});

test('飞牛独立打包保留发行检查，不注入签名目录', { skip: process.platform !== 'linux' || process.arch !== 'x64' }, t => {
  const dir = mkdtempSync(join(tmpdir(), 'jbots-fnos-cargo-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, 'fnpack'), '#!/bin/sh\nexit 99\n', { mode: 0o755 });
  writeFileSync(join(dir, 'cargo'), `#!/bin/sh
printf 'url=%s\npubkey=%s\n' "\${JBOTS_CATALOG_URL-unset}" "\${JBOTS_CATALOG_PUBKEY-unset}"
printf '%s\n' "$@"
exit 73
`, { mode: 0o755 });
  const result = spawnSync('bash', ['scripts/jbots/package-fnos.sh'], {
    cwd: root, encoding: 'utf8', windowsHide: true,
    env: { ...process.env, ...injectedCatalog, PATH: `${dir}:${process.env.PATH}`, FNPACK: join(dir, 'fnpack') },
  });
  assert.equal(result.status, 73, result.stderr);
  assert.deepEqual(result.stdout.trimEnd().split('\n'), [
    'url=unset', 'pubkey=unset',
    'build', '--locked', '-j', '1', '--features', 'jbots-updates',
    '-p', 'openbitfun-link-node', '--bin', 'openbitfun-link-node', '-p', 'openbitfun-relay-server', '--bin', 'jbots-relay',
  ]);
});

const empty = { services: {}, links: {}, updates: {} };
test('桌面与 CLI 共用独立策略，缺省不注入任何外部地址或上游公钥', () => {
  const desktop = resolvePackageProduct(parseArgs(plan(['desktop']).steps[0].slice(1))).productEnv;
  const cli = selectedCliPlan(plan(['cli']).steps[1].slice(2), 'build').environment;
  for (const [key, value] of Object.entries(serviceEnvironment(empty))) {
    assert.equal(value, key === 'JBOTS_SERVICES' ? '1' : '');
    assert.equal(desktop[key], cli[key]);
    assert.equal(resolvePackageProduct().productEnv[key], undefined);
  }
});

test('服务、链接和更新源独立且不覆盖模型环境', () => {
  const env = serviceEnvironment({
    services: { account: 'https://account.example/api', relay: 'https://relay.example/directory' },
    links: { home: 'https://home.example' },
    updates: { desktop: { url: 'https://updates.example/latest.json', pubkey: 'fixture' } },
  });
  assert.equal(env.JBOTS_ACCOUNT_URL, 'https://account.example/api');
  assert.equal(env.JBOTS_RELAY_URL, 'https://relay.example/directory');
  assert.equal(env.JBOTS_HOME_URL, 'https://home.example/');
  assert.equal(env.JBOTS_UPDATE_URL, 'https://updates.example/latest.json');
  assert.equal(env.JBOTS_CLI_UPDATE_URL, '');
  assert.equal(env.JBOTS_UPDATE_FALLBACK, '');
  assert.equal(env.JBOTS_MARKET_URL, '');
  assert.ok(Object.keys(env).every(k => /^JBOTS_/.test(k)));
});

test('拒绝误填字段、带凭据地址和不完整的更新配置', () => {
  for (const account of ['http://example.org', 'https://user@example.org', 'https://example.org/?q=test', null]) {
    assert.throws(() => serviceEnvironment({ ...empty, services: { account } }));
  }
  assert.throws(() => serviceEnvironment({ ...empty, services: { model: '' } }));
  for (const cli of [{ pubkey: 'fixture' }, { url: 'https://example.org' }, { fallback: 'https://example.org' }]) {
    assert.throws(() => serviceEnvironment({ ...empty, updates: { cli } }));
  }
});

test('Linux 发行只消费本次 JBots 桌面构建，不接受外部产物或产品覆盖', () => {
  for (const command of ['appimage', 'deb', 'linux']) {
    for (const arg of ['--skip-build', '--profile=dev', '--product-config=other']) {
      assert.throws(() => plan([command, arg]), /用法/);
    }
    if (process.platform !== 'linux') {
      assert.throws(() => plan([command]), /Linux/);
      continue;
    }
    for (const args of [[], ['--profile', 'release-fast']]) {
      const { desktop, steps } = plan([command, ...args]);
      assert.deepEqual(steps, [plan(['desktop', ...args]).steps[0],
        ['scripts/jbots/package-linux.sh', command, desktop.output, desktop.assemblyDigest, args[1] ?? 'release']]);
      assert.match(desktop.assemblyDigest, /^[a-f0-9]{64}$/);
    }
  }
});

test('一个用户 scope 包含构建与打包，并验证内核实际应用的限额', () => {
  const steps = [['scripts/desktop-nsh-package.mjs'], ['scripts/jbots/package-linux.sh', 'linux']];
  const args = scopeArgs(steps);
  assert.deepEqual(args.slice(0, -3), ['--user', '--scope', '--expand-environment=no',
    '--property=MemoryHigh=15G', '--property=MemoryMax=16G', '--property=MemorySwapMax=0', '--property=CPUQuota=1200%', '--']);
  assert.deepEqual(JSON.parse(args.at(-1)), steps);

  const group = '/user.slice/run-fixture.scope';
  const limits = { 'memory.high': '16106127360', 'memory.max': '17179869184', 'memory.swap.max': '0', 'cpu.max': '1200000 100000' };
  const read = (overrides = {}, membership = `0::${group}\n`) => path => {
    if (path === '/proc/self/cgroup') return membership;
    assert.equal(path, join('/sys/fs/cgroup', group, path.split(/[\\/]/).at(-1)));
    const key = path.split(/[\\/]/).at(-1);
    return `${overrides[key] ?? limits[key]}\n`;
  };
  assert.doesNotThrow(() => verifyScope(read()));
  for (const name of Object.keys(limits)) assert.throws(() => verifyScope(read({ [name]: 'max' })), /未生效/);
  assert.throws(() => verifyScope(read({}, '2:memory:/\n')), /cgroup v2/);
  assert.throws(() => verifyScope(path => {
    if (path === '/proc/self/cgroup') return `0::${group}\n`;
    throw new Error('缺少内核控制器');
  }), /缺少内核控制器/);
});

test('受限构建覆盖并发变量，不继承调用者的 Cargo jobserver', () => {
  const base = { CARGO_BUILD_JOBS: '20', OPENBITFUN_PARALLEL_CARGO: '1',
    DPKG_DEB_THREADS_MAX: '16', MAKEFLAGS: '-j8', CARGO_MAKEFLAGS: '-j8', OPENBITFUN_PREBUILT_UI: '1', KEEP: 'value' };
  assert.deepEqual(buildEnvironment(base, true), { CARGO_BUILD_JOBS: '8', OPENBITFUN_PARALLEL_CARGO: '0',
    CMAKE_BUILD_PARALLEL_LEVEL: '8', DPKG_DEB_THREADS_MAX: '12', UV_THREADPOOL_SIZE: '12', RAYON_NUM_THREADS: '12', KEEP: 'value' });
  const expected = { ...base };
  delete expected.OPENBITFUN_PREBUILT_UI;
  assert.deepEqual(buildEnvironment(base, false), expected);
});

test('AppImage 的 mksquashfs 收到十二线程上限并保留原参数', { skip: process.platform !== 'linux' }, t => {
  const cwd = mkdtempSync(join(tmpdir(), 'jbots-package-test-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  mkdirSync(join(cwd, 'scripts/jbots/desktop/linux'), { recursive: true });
  writeFileSync(join(cwd, 'mksquashfs'), '#!/bin/sh\nprintf "%s\\n" "$@"\n', { mode: 0o755 });
  for (const script of ['scripts/jbots/package-linux.sh', 'scripts/jbots/desktop/linux/package-linux.sh']) {
    writeFileSync(join(cwd, script), 'mksquashfs "$1" "$2" -noappend\n');
    const [command, ...args] = stepCommand([script, 'App Dir', 'out.squashfs'], true);
    const result = spawnSync(command, args, { cwd, encoding: 'utf8', windowsHide: true,
      env: { ...process.env, PATH: `${cwd}:${process.env.PATH}` } });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, 'App Dir\nout.squashfs\n-noappend\n-processors\n12\n', script);
  }
});

test('检查不依赖 systemd，scope 启动失败不执行任何构建步骤', { skip: process.platform !== 'linux' }, t => {
  const cwd = mkdtempSync(join(tmpdir(), 'jbots-scope-test-'));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env, PATH: cwd };
  const check = spawnSync(process.execPath, ['scripts/jbots/build.mjs', 'check'], { cwd: root, env, encoding: 'utf8', windowsHide: true });
  assert.equal(check.status, 0, check.stderr);
  assert.deepEqual(JSON.parse(check.stdout).steps, []);

  const run = () => spawnSync(process.execPath, ['--input-type=module', '-e',
    `import { runLimitedBuild } from './scripts/jbots/limits.mjs';
     process.exitCode = runLimitedBuild([['-e', 'console.log("UNEXPECTED STEP")']], process.cwd());`],
  { cwd: root, env, encoding: 'utf8', windowsHide: true });
  const missing = run();
  assert.equal(missing.status, 1);
  assert.match(missing.stderr, /ENOENT.*不会回退/);
  assert.equal(missing.stdout, '');

  writeFileSync(join(cwd, 'systemd-run'), '#!/bin/sh\necho "user bus unavailable" >&2\nexit 73\n', { mode: 0o755 });
  const refusal = run();
  assert.equal(refusal.status, 73);
  assert.match(refusal.stderr, /user bus unavailable/);
  assert.match(refusal.stderr, /不会回退/);
  assert.equal(refusal.stdout, '');
});
