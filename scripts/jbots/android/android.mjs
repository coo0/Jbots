import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { mobilePackageCommand } from '../../package-mobile-nsh.mjs';
import { syncVendorAssets } from '../../sync-nsh-vendor-assets.mjs';
import { signDebug } from './android-sign.mjs';
import { plan } from '../build.mjs';
import { verifyScope } from '../limits.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const source = join(root, 'src/apps/mobile-nsh');
const readJson = path => JSON.parse(readFileSync(path, 'utf8'));

export function androidManifest(product, config = readJson(join(root, 'products/jbots/mobile/android.json'))) {
  const { id, version, build } = config;
  if (id !== 'com.jbots.mobile' || typeof version !== 'string' || !/^\d+\.\d+\.\d+$/.test(version) ||
      !Number.isInteger(build) || build < 1 || build > 2100000000 || product.displayName !== 'JBots') {
    throw new Error('Invalid JBots Android identity or version');
  }
  const base = readJson(join(source, 'nsh.json'));
  const android = { ...base.android, permissions: [...new Set([...(base.android?.permissions ?? []), 'VIBRATE'])] };
  return { ...base, android, id, version, build, name: product.displayName, icon: './icon.png' };
}

export function androidEnvironment(home, base) {
  const sdk = join(home, 'sdk');
  const java = join(home, 'jdk');
  const rust = join(home, 'rustup/toolchains/1.100.1-x86_64-unknown-linux-gnu/bin');
  return {
    ...base, JAVA_HOME: java, ANDROID_HOME: sdk, ANDROID_SDK_ROOT: sdk,
    ANDROID_NDK_HOME: join(sdk, 'ndk/27.2.12479018'), ANDROID_USER_HOME: join(home, 'android-user'),
    GRADLE_USER_HOME: join(home, 'gradle'), RUSTUP_HOME: join(home, 'rustup'), CARGO_HOME: join(home, 'cargo'),
    CARGO_TARGET_DIR: join(home, 'target'), CARGO_BUILD_JOBS: '1',
    CARGO_PROFILE_RUNNER_LTO: 'off', CARGO_PROFILE_RUNNER_CODEGEN_UNITS: '64', CARGO_PROFILE_RUNNER_OPT_LEVEL: '1',
    PATH: [rust, join(home, 'cargo/bin'), join(java, 'bin'), join(sdk, 'platform-tools'), join(root, 'node_modules/.bin'), base.PATH].join(':'),
  };
}

// Only the packaging job uses runner-managed SDKs. It has no JBots signing credentials.
export function runnerEnvironment(base) {
  for (const key of ['ANDROID_HOME', 'JAVA_HOME', 'RUNNER_TEMP', 'PATH']) {
    if (!base[key]) throw new Error(`Missing ${key}`);
  }
  const defaults = androidEnvironment(base.RUNNER_TEMP, base);
  return { ...base, ANDROID_SDK_ROOT: base.ANDROID_HOME,
    ANDROID_NDK_HOME: join(base.ANDROID_HOME, 'ndk/27.2.12479018'),
    CARGO_TARGET_DIR: defaults.CARGO_TARGET_DIR, CARGO_BUILD_JOBS: '1', RAYON_NUM_THREADS: '2',
    CARGO_PROFILE_RUNNER_LTO: defaults.CARGO_PROFILE_RUNNER_LTO,
    CARGO_PROFILE_RUNNER_CODEGEN_UNITS: defaults.CARGO_PROFILE_RUNNER_CODEGEN_UNITS,
    CARGO_PROFILE_RUNNER_OPT_LEVEL: defaults.CARGO_PROFILE_RUNNER_OPT_LEVEL };
}

export function build() {
  verifyScope();
  const { desktop } = plan(['check']);
  const manifest = androidManifest(desktop);
  const home = join(homedir(), '.local/share/jbots-android');
  const stageOnly = process.argv[2] === '--stage-ci';
  if (process.argv.length !== (stageOnly ? 3 : 2) || (process.env.GITHUB_ACTIONS === 'true' && !stageOnly)) {
    throw new Error('Unexpected Android packaging mode');
  }
  Object.assign(process.env, stageOnly ? runnerEnvironment(process.env) : androidEnvironment(home, process.env));
  const tools = join(process.env.ANDROID_HOME, 'build-tools/35.0.0');
  const dist = join(root, 'dist/jbots/android');
  mkdirSync(dist, { recursive: true });
  // Keep the app at its original depth: Cargo resolves workspace inheritance by path.
  const app = mkdtempSync(join(root, 'src/apps/.jbots-android-'));
  try {
    for (const file of ['App.tsx', 'nsh.lock', 'tsconfig.json', 'src', 'native']) {
      cpSync(join(source, file), join(app, file), { recursive: true, filter: path => path !== join(source, 'native/target') });
    }
    // Opt in only in the generated JBots app, for both the host description and Android library.
    const cargo = join(app, 'native/Cargo.toml');
    const native = readFileSync(cargo, 'utf8');
    if (!native.includes('[features]\n') || !native.includes('jbots = [')) throw new Error('Missing NAS sign-in feature');
    writeFileSync(cargo, native.replace('[features]\n', '[features]\ndefault = ["jbots"]\n'));
    syncVendorAssets({ targets: [join(app, 'assets/vendor')] });
    copyFileSync(desktop.icons.linux, join(app, 'icon.png'));
    // Register the launcher artwork before the shared UI mounts, only in this projection.
    writeFileSync(join(app, 'src/productArtwork.ts'), `import icon from "../icon.png";
import { setDesktopArtwork } from "../../../nsh-ui/src/productArtwork";
setDesktopArtwork({ mark: icon.url, icon: icon.url });
`);
    const entry = join(app, 'App.tsx');
    writeFileSync(entry, `import "./src/productArtwork";\n${readFileSync(entry, 'utf8')}`);
    writeFileSync(join(app, 'nsh.json'), JSON.stringify(manifest));
    const { command, args, out } = mobilePackageCommand(['android', '--abi', 'arm64-v8a', '-o', join(app, '.nsh', 'apk')], process.env, app);
    execFileSync(command, args, { cwd: root, stdio: 'inherit', windowsHide: true });
    const input = join(out, `${manifest.name}.apk`);
    const badging = execFileSync(join(tools, 'aapt'), ['dump', 'badging', input], { encoding: 'utf8', windowsHide: true });
    if (!badging.includes(`package: name='${manifest.id}' versionCode='${manifest.build}' versionName='${manifest.version}'`) ||
        !badging.includes(`application-label:'${manifest.name}'`) || !/^native-code: 'arm64-v8a'$/m.test(badging)) {
      throw new Error('Unexpected JBots APK identity or ABI');
    }
    const library = execFileSync('unzip', ['-p', input, 'lib/arm64-v8a/libnsh.so'], {
      maxBuffer: 256 * 1024 * 1024, windowsHide: true,
    });
    if (!library.includes('NAS directory identity mismatch') || !library.includes('jbots-identity.sealed')) {
      throw new Error('JBots binding or sealed credential storage missing from Android library');
    }
    if (stageOnly) {
      copyFileSync(input, join(dist, 'candidate.apk'));
      return;
    }
    const filename = `${manifest.name}-${manifest.version}-android-arm64-v8a-debug.apk`;
    const output = join(dist, filename);
    const certificate = signDebug({ input, output, tools });
    const sha256 = createHash('sha256').update(readFileSync(output)).digest('hex');
    writeFileSync(`${output}.sha256`, `${sha256}  ${filename}\n`);
    console.log({ output, sha256, certificate });
  } finally {
    rmSync(app, { recursive: true, force: true });
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) build();
