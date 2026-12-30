// Stage immutable copies per patch digest so Cargo, other apps and concurrent
// builds stay isolated. Rendering and accessibility follow each native host.
// When upgrading NSH, update `patches/nsh-<version>/` and the crate
// `checksum` table below per `docs/architecture/nsh-frontend.md#upgrading-nsh`.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync,
  realpathSync, renameSync, rmSync,
} from 'node:fs';
import { homedir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { downloadAsset, downloadAssetSync } from './ci/download-asset.mjs';
import { findMatchingNsh, NSH_VERSION, NSH_WEB_ASSET } from './ci/install-nsh.mjs';

const root = path.resolve(import.meta.dirname, '..');
const version = NSH_VERSION.slice(1);
const patches = path.join(root, 'patches', `nsh-${version}`);
const cache = path.join(root, 'target', 'nsh-runtime', version);
const checksum = {
  macos: '0a0336c791ce8c021382a6bebb69ff37c6d2aa427c8112e8faf0a3bcb1e80b03',
  windows: '2ecad63c4d7d325f0b0e1ab5a165e9d3aa09af63e77a7c0d43c24fab56faa931',
  linux: 'af0e0dbfe9eeaf565687973b82f735199bfe3be4bae8aea61ca169d67d2c5c40',
};
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

function prepare(name, inputs, build) {
  const hash = createHash('sha256').update(readFileSync(fileURLToPath(import.meta.url)));
  for (const input of inputs) hash.update(readFileSync(input));
  const dest = path.join(cache, `${name}-${hash.digest('hex').slice(0, 20)}`);
  if (!existsSync(dest)) {
    mkdirSync(cache, { recursive: true });
    const stage = mkdtempSync(path.join(cache, `.${name}-`));
    try {
      build(stage);
      try { renameSync(stage, dest); }
      catch (error) { if (!existsSync(dest)) throw error; }
    } finally {
      rmSync(stage, { recursive: true, force: true });
    }
  }
  return dest;
}

function run(tool, args, cwd, env = process.env) {
  execFileSync(tool, args, { cwd, env, windowsHide: true, stdio: 'inherit' });
}

export function applyPatch(stage, patch, exclude = []) {
  // Normalize CRLF so Windows checkouts materialized before `.gitattributes`
  // pinned LF still apply cleanly onto LF crate tarballs and runtime files.
  const input = readFileSync(patch, 'utf8').replace(/\r\n/g, '\n');
  try {
    execFileSync('git', ['apply', '--no-index', '--whitespace=nowarn', ...exclude.map(file => '--exclude=' + file), '-'], {
      cwd: stage,
      env: { ...process.env, GIT_CEILING_DIRECTORIES: path.dirname(stage) },
      input,
      windowsHide: true,
      stdio: ['pipe', 'inherit', 'inherit'],
    });
  } catch (error) {
    throw new Error(
      `Failed to apply patch ${patch}: ${error instanceof Error ? error.message : String(error)}`,
      { cause: error },
    );
  }
}

function crateSource(crate, digest, sourcePatches, env) {
  return prepare(crate, sourcePatches, stage => {
    const filename = `${crate}-${version}.crate`;
    const registry = path.join(env.CARGO_HOME || path.join(homedir(), '.cargo'), 'registry', 'cache');
    const local = existsSync(registry) && readdirSync(registry)
      .map(index => path.join(registry, index, filename)).find(file => existsSync(file));
    const archive = local || downloadAssetSync({
      asset: filename, sha256: digest, url: `https://static.crates.io/crates/${crate}/${filename}`,
    }, stage, env);
    if (local && sha256(readFileSync(local)) !== digest) throw new Error(`Checksum mismatch for ${filename}`);
    run('tar', ['-xf', archive, '--strip-components', '1'], stage, env);
    if (!local) rmSync(archive);
    for (const patch of sourcePatches) applyPatch(stage, patch);
  });
}

export function platformSource(platform, env = process.env) {
  return crateSource(`nsh-platform-${platform}`, checksum[platform], [path.join(patches, `${platform}.patch`)], env);
}

function pinnedNsh(env) {
  const nsh = findMatchingNsh({ env });
  if (!nsh) throw new Error(`OpenBitFun requires nsh ${version}. Run pnpm install (or pnpm run nsh:install).`);
  return nsh.binary;
}

export function isInstalledComponentCurrent(runtimeDir, component, expectedVersion = version) {
  const dir = path.join(runtimeDir, component);
  if (!existsSync(dir)) return false;
  const recordPath = path.resolve(runtimeDir, '..', 'components', `${component}.json`);
  if (!existsSync(recordPath)) return true;
  try {
    const record = JSON.parse(readFileSync(recordPath, 'utf8'));
    return typeof record?.version === 'string' && record.version === expectedVersion;
  } catch {
    return false;
  }
}

function webInputs(development) {
  return ['nsh.js', 'browser/standard.js', 'browser/bootstrap.js', development ? 'nsh-dev.wasm' : 'nsh-browser.wasm'];
}

export function installedWebSource(runtime, development, explicit = false) {
  const source = path.join(runtime, 'web');
  if (!explicit && !isInstalledComponentCurrent(runtime, 'web')) return null;
  const missing = webInputs(development).find(file => !existsSync(path.join(source, file)));
  if (!missing) return source;
  if (explicit) throw new Error(`NSH_RUNTIME is missing ${path.join(source, missing)}. Fix or unset NSH_RUNTIME.`);
  return null;
}

function webSource(env, development) {
  const binary = pinnedNsh(env);
  const runtime = env.NSH_RUNTIME || path.resolve(path.dirname(realpathSync(binary)), '../runtime');
  return installedWebSource(runtime, development, Boolean(env.NSH_RUNTIME));
}

// Prefer a matching installed component. On a cold install, use the release
// archive directly: `nsh component add web` fetches a second checksum file
// with its own trust store. Never modify a shared or read-only NSH install.
function stageWebRuntime(source, archive, env, development) {
  const patch = path.join(patches, 'web.patch');
  const inputs = source ? webInputs(development).map(file => path.join(source, file)) : [archive];
  // Both wasm variants ship in the same verified archive.
  const runtime = prepare(source && development ? 'web-dev' : 'web', [patch, ...inputs], stage => {
    const web = path.join(stage, 'web');
    if (source) cpSync(source, web, { recursive: true });
    else run('tar', ['-xf', archive, '--strip-components', '2', 'nsh/runtime/web'], stage, env);
    applyPatch(web, patch);
  });
  return { ...env, NSH_RUNTIME: runtime };
}

export function webRuntimeEnv(env = process.env, development = false) {
  const source = webSource(env, development);
  const archive = source ? null : downloadAssetSync(NSH_WEB_ASSET, cache, env);
  return stageWebRuntime(source, archive, env, development);
}

export async function webRuntimeEnvAsync(env = process.env, development = false, { signal } = {}) {
  signal?.throwIfAborted();
  const source = webSource(env, development);
  const archive = source ? null : await downloadAsset(NSH_WEB_ASSET, cache, { env, signal });
  signal?.throwIfAborted();
  return stageWebRuntime(source, archive, env, development);
}

// iOS and Android use the stock NSH runtime. package-mobile-nsh.mjs adds
// Android's loopback policy when linking the app manifest.
export function iosRuntimeEnv(env = process.env) {
  return { ...env };
}

// The HarmonyOS adapter is a separately locked NSH module. Give this build
// its own installed copy so other NSH applications keep their upstream module.
function harmonyAdapter(env, desktop) {
  const lock = path.join(root, 'src/apps/mobile-nsh/nsh.lock');
  const adapter = JSON.parse(readFileSync(lock, 'utf8')).packages.find(pkg => pkg.name === 'nsh-platform-harmonyos');
  const patch = path.join(patches, 'harmonyos.patch');
  const iconGenerator = path.join(root, 'scripts', 'harmonyos-icon.mjs');
  const mark = path.join(root, 'design-system/packages/ui/src/brand/assets/openbitfun-app-mark.png');
  const home = prepare(desktop ? 'harmonyos-pc' : 'harmonyos', [lock, patch, iconGenerator, mark], stage => {
    const url = new URL(adapter.source.slice(4).split('?')[0]);
    const repository = path.join(env.NSH_HOME || path.join(homedir(), '.nsh'), 'nshms', '.git', url.hostname, url.pathname.slice(1));
    const archive = path.join(stage, 'source.tar');
    const args = ['archive', '--format=tar', '-o', archive, adapter.commit];
    try {
      execFileSync('git', ['-C', repository, ...args], { windowsHide: true, stdio: 'pipe' });
    } catch {
      const clone = path.join(stage, 'source');
      run('git', ['init', '--bare', clone], stage, env);
      run('git', ['-C', clone, 'fetch', '--depth=1', url.href, adapter.commit], stage, env);
      run('git', ['-C', clone, ...args], stage, env);
      rmSync(clone, { recursive: true });
    }
    const dest = path.join(stage, 'nshms', adapter.dir);
    mkdirSync(dest, { recursive: true });
    run('tar', ['-xf', archive], dest, env);
    rmSync(archive);
    // Keep the upstream desktop templates. Mobile overrides the window,
    // keyboard, icon and device types independently of the NSH API fixes.
    if (desktop) {
      applyPatch(dest, patch, ['src/project.rs', 'arkts/src/main/module.json5', 'template/*']);
      return;
    }
    applyPatch(dest, patch);
    run(process.execPath, [iconGenerator, mark, path.join(dest, 'template/AppScope/resources/base/media')], stage, env);
  });
  return { home, source: path.join(home, 'nshms', adapter.dir) };
}

export function harmonyDesktopSource(env = process.env) {
  return harmonyAdapter(env, true).source;
}

export function harmonyRuntimeEnv(env = process.env) {
  return { ...env, NSH_HOME: harmonyAdapter(env, false).home };
}

export function androidRuntimeEnv(env = process.env) {
  return { ...env };
}

export function runtimeEnv(target, env = process.env, development = false) {
  switch (target) {
    case 'web': return webRuntimeEnv(env, development);
    case 'android': return androidRuntimeEnv(env);
    case 'harmonyos': return harmonyRuntimeEnv(env);
    case 'ios':
    case 'ios-simulator': return iosRuntimeEnv(env);
    default: throw new Error(`Unsupported NSH target: ${target}`);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const target = args.indexOf('--target');
  if (target < 0) throw new Error('Specify the NSH target with --target');
  run(pinnedNsh(process.env), args, process.cwd(), runtimeEnv(args[target + 1], process.env, args[0] !== 'package'));
}
