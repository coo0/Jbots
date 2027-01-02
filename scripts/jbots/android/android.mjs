import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { mobilePackageCommand } from '../../package-mobile-nsh.mjs';
import { syncVendorAssets } from '../../sync-nsh-vendor-assets.mjs';
import { signDebug } from './android-sign.mjs';
import { plan } from '../build.mjs';
import { release } from '../release/version.mjs';
import { verifyScope } from '../limits.mjs';
import { readCatalogEnvironment } from '../shared/services.mjs';

const root = fileURLToPath(new URL('../../../', import.meta.url));
const source = join(root, 'src/apps/mobile-nsh');
const readJson = path => JSON.parse(readFileSync(path, 'utf8'));

export function androidManifest(product, config = readJson(join(root, 'products/jbots/mobile/android.json')),
  installer = Boolean(readCatalogEnvironment(root).JBOTS_CATALOG_URL)) {
  const { id } = config;
  const { android: version, build } = release;
  if (id !== 'com.jbots.mobile' || 'version' in config || 'build' in config || product.displayName !== 'JBots') {
    throw new Error('Invalid JBots Android identity or version');
  }
  const base = readJson(join(source, 'nsh.json'));
  const android = { ...base.android, permissions: [...new Set([...(base.android?.permissions ?? []), 'VIBRATE'])] };
  if (installer) android.permissions.push('REQUEST_INSTALL_PACKAGES');
  return { ...base, android, id, version, build, name: product.displayName, icon: './icon.png' };
}

// NSH supplies classes.dex. Include only the JBots callback in a second DEX before
// either signing path, without changing the shared runtime or adding a Gradle project.
export function addAndroidInstaller(input, work, sdk, java) {
  const tools = join(sdk, 'build-tools/35.0.0');
  const platform = join(sdk, 'platforms/android-35/android.jar');
  const run = (command, args) => execFileSync(command, args, { cwd: work, windowsHide: true });
  const classes = join(work, 'com/jbots/mobile');
  run(join(java, 'bin/javac'), ['--release', '8', '-classpath', platform, '-d', work,
    join(source, 'native/android/UpdateInstaller.java')]);
  run(join(tools, 'd8'), ['--min-api', '26', '--thread-count', '1', '--lib', platform, '--output', work,
    ...readdirSync(classes).filter(file => file.endsWith('.class')).map(file => join(classes, file))]);
  renameSync(join(work, 'classes.dex'), join(work, 'classes2.dex'));
  const copy = join(work, 'installer.apk');
  copyFileSync(input, copy);
  run(join(tools, 'aapt'), ['add', copy, 'classes2.dex']);
  const aligned = join(work, 'aligned.apk');
  run(join(tools, 'zipalign'), ['-P', '16', '4', copy, aligned]);
  run(join(tools, 'zipalign'), ['-c', '-P', '16', '4', aligned]);
  return aligned;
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

export function androidPackageCommand(app, base = process.env) {
  return mobilePackageCommand(['android', '--abi', 'arm64-v8a', '-o', join(app, '.nsh', 'apk')],
    { ...base, ...readCatalogEnvironment(root) }, app);
}

export function verifyAndroidScope(stageOnly, read) {
  verifyScope(read, stageOnly ? { memory: { MemoryHigh: 7, MemoryMax: 8 }, cpuCount: 2 } : undefined);
}

export function build() {
  const stageOnly = process.argv[2] === '--stage-ci';
  verifyAndroidScope(stageOnly);
  const { desktop } = plan(['check']);
  const manifest = androidManifest(desktop);
  const home = join(homedir(), '.local/share/jbots-android');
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
    const { command, args, env, out } = androidPackageCommand(app);
    execFileSync(command, args, { cwd: root, env, stdio: 'inherit', windowsHide: true });
    const baseApk = join(out, `${manifest.name}.apk`);
    const installer = manifest.android.permissions.includes('REQUEST_INSTALL_PACKAGES');
    const input = installer ? addAndroidInstaller(baseApk, mkdtempSync(join(app, '.installer-')),
      process.env.ANDROID_HOME, process.env.JAVA_HOME) : baseApk;
    const badging = execFileSync(join(tools, 'aapt'), ['dump', 'badging', input], { encoding: 'utf8', windowsHide: true });
    if (installer !== badging.includes("name='android.permission.REQUEST_INSTALL_PACKAGES'") ||
        (installer && !badging.includes(`uses-permission: name='${manifest.id}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION'`))) {
      throw new Error('Unexpected JBots Android installer permissions');
    }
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
