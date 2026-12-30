import path from 'node:path';
import { harmonyVersionCode, verifyPcHap } from './ci/harmonyos-pc-package.mjs';

const args = process.argv.slice(2).filter((arg) => arg !== '--');
const ohos = 'aarch64-unknown-linux-ohos';
// The OHOS runner is a Stage library. Keep the generator, runtime, Cargo
// output and generated DevEco project in the caller's private build directory.
async function packageHarmonyDesktop() {
  const { parseArgs } = await import('node:util');
  const { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } = await import('node:fs');
  const { root, run, buildNativeUi, copyUiBundle, backendResources, copyResources, requireFiles, dshProfileResource } =
    await import('./desktop-nsh-package-common.mjs');
  const { harmonyDesktopSource, webRuntimeEnv } = await import('./nsh-motion-runtime.mjs');
  const { readNshVersion, resolveNshEnvironment } = await import('./build-desktop-web-ui.mjs');
  const { NSH_VERSION } = await import('./ci/install-nsh.mjs');
  const { writeUiBundleManifest } = await import('./write-ui-bundle-manifest.mjs');
  const { join, resolve } = path;
  const str = { type: 'string' };
  const { values } = parseArgs({ args, options: {
    target: str, profile: { type: 'string', default: 'release-fast' },
    'work-dir': str, version: str, 'dsh-profile': str,
  } });
  if (values.profile !== 'release-fast' || !values['work-dir']) {
    throw new Error('HarmonyOS desktop requires --work-dir <build directory> --profile release-fast');
  }
  const work = resolve(values['work-dir']);
  const stage = join(work, 'stage');
  const app = join(root, 'src/apps/desktop-nsh');
  const profile = values.profile;
  const version = values.version ?? JSON.parse(readFileSync(join(app, 'nsh.json'), 'utf8')).version;
  const versionCode = harmonyVersionCode(version);
  const sdk = process.env.OHOS_SDK_NATIVE;
  if (!sdk) throw new Error('Set OHOS_SDK_NATIVE to the HarmonyOS SDK native directory');
  const clang = join(sdk, 'llvm/bin/aarch64-unknown-linux-ohos-clang');
  const env = resolveNshEnvironment({
    ...process.env,
    OHOS_NDK_HOME: path.dirname(sdk),
    LIBCLANG_PATH: join(sdk, 'llvm/lib'),
    AR_aarch64_unknown_linux_ohos: join(sdk, 'llvm/bin/llvm-ar'),
    RANLIB_aarch64_unknown_linux_ohos: join(sdk, 'llvm/bin/llvm-ranlib'),
    CC_aarch64_unknown_linux_ohos: clang,
    CXX_aarch64_unknown_linux_ohos: clang + '++',
    CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER: clang,
    BINDGEN_EXTRA_CLANG_ARGS_aarch64_unknown_linux_ohos: '--target=aarch64-linux-ohos --sysroot=' + join(sdk, 'sysroot') + ' -D__MUSL__',
  });
  if ('v' + readNshVersion(env) !== NSH_VERSION) {
    throw new Error('Install NSH ' + NSH_VERSION + ' with pnpm run nsh:install');
  }
  mkdirSync(work, { recursive: true });
  const ui = join(work, 'ui');
  const web = join(work, 'web', 'OpenBitFun');
  const main = join(stage, 'entry/src/main');
  const libs = join(stage, 'entry/libs/arm64-v8a');
  const extension = join(work, 'extension-host.js');
  const adapter = harmonyDesktopSource(env);
  const generator = join(adapter, 'target/debug/nsh-platform-harmonyos');
  run('cargo', ['build', '--locked', '--bin', 'nsh-platform-harmonyos', '--target-dir', join(adapter, 'target')],
    { cwd: adapter, env });
  // Use the generator's release build directly, without a second debug runner.
  run(generator, ['package', app, '--arch', 'arm64', '--no-hap', '-o', stage], {
    env: { ...env, NSH_HARMONYOS_SOURCE: adapter, NSH: 'nsh',
      CARGO_PROFILE_RELEASE_OPT_LEVEL: 's', CARGO_PROFILE_RELEASE_LTO: 'false',
      CARGO_PROFILE_RELEASE_CODEGEN_UNITS: '16' },
  });
  const backend = join(root, 'target', ohos, profile, 'libopenbitfun_desktop_lib.so');
  run('cargo', ['build', '--locked', '-p', 'openbitfun-desktop', '--lib', '--target', ohos,
    '--profile', profile, '--target-dir', join(root, 'target'),
    '--config', 'profile.release-fast.opt-level="s"'], { env });
  run('nsh', ['package', 'src/nsh-ui/WebApp.tsx', '--target', 'web', '-o', join(work, 'web')],
    { env: webRuntimeEnv(env) });
  run('bun', ['build', './src/main.ts', '--target=bun', '--outfile=' + extension],
    { cwd: join(root, 'src/apps/extension-host') });
  {
    const projectFile = join(stage, 'build-profile.json5');
    const project = JSON.parse(readFileSync(projectFile, 'utf8'));
    project.app.signingConfigs = [];
    for (const product of project.app.products) delete product.signingConfig;
    writeFileSync(projectFile, JSON.stringify(project, null, 2));
    const appFile = join(stage, 'AppScope/app.json5');
    const config = JSON.parse(readFileSync(appFile, 'utf8'));
    config.app.bundleName = 'com.openbitfun.desktop';
    config.app.versionName = version;
    config.app.versionCode = versionCode;
    writeFileSync(appFile, JSON.stringify(config, null, 2));
  }
  requireFiles([backend, join(libs, 'libnsh_platform_harmonyos.so'), extension, join(web, 'index.html'), join(main, 'module.json5')]);
  buildNativeUi({ nshOut: ui, target: ohos, env, release: true });
  const raw = join(main, 'resources/rawfile');
  const resources = join(main, 'resources/resfile');
  rmSync(raw, { recursive: true, force: true });
  copyUiBundle(ui, raw);
  writeUiBundleManifest(web, { nsh: NSH_VERSION.slice(1) });
  const dshProfile = dshProfileResource(values['dsh-profile'] && resolve(values['dsh-profile']));
  const pairs = backendResources({ webSite: web, dshProfile }).map(([file, name]) =>
    [name === 'resources/ext-host/extension-host.js' ? extension : file, name]);
  requireFiles(pairs.map(([file]) => file));
  rmSync(resources, { recursive: true, force: true });
  copyResources(pairs, resources);
  run(join(sdk, 'llvm/bin/llvm-strip'), ['--strip-unneeded', '-o', join(libs, path.basename(backend)), backend]);
  const media = join(stage, 'AppScope/resources/base/media');
  rmSync(join(media, 'app_icon.svg'), { force: true });
  cpSync(join(root, 'src/apps/desktop/icons/openbitfun-app-icon.png'), join(media, 'app_icon.png'));
  cpSync(join(app, 'harmonyos'), join(main, 'ets/entryability'), {
    recursive: true, filter: file => file === join(app, 'harmonyos') || file.endsWith('.ets'),
  });
  // Reuse NSH's system paste button when cross-app reads need user consent.
  const index = join(stage, 'nsh/index.ets');
  const exports = readFileSync(index, 'utf8');
  const clipboard = "export { NativeClipboard } from './src/main/ets/features/NativeClipboard';";
  if (!exports.includes(clipboard)) writeFileSync(index, exports + '\n' + clipboard + '\n');
  // The default resource filter strips the DSH profile's hidden build stamp.
  // The caller supplies a generated project containing only the staged assets.
  const buildPath = join(stage, 'entry/build-profile.json5');
  const build = JSON.parse(readFileSync(buildPath, 'utf8'));
  build.buildOption.resOptions = { ...build.buildOption.resOptions, ignoreResourcePattern: ['**/.DS_Store'] };
  writeFileSync(buildPath, JSON.stringify(build, null, 2));
  const modulePath = join(main, 'module.json5');
  const config = JSON.parse(readFileSync(modulePath, 'utf8'));
  const mod = config.module;
  mod.deviceTypes = ['2in1'];
  mod.abilities.find(ability => ability.name === mod.mainElement).srcEntry = './ets/entryability/DesktopAbility.ets';
  const permission = 'ohos.permission.CUSTOM_SCREEN_CAPTURE';
  const persist = 'ohos.permission.FILE_ACCESS_PERSIST';
  const downloads = 'ohos.permission.READ_WRITE_DOWNLOAD_DIRECTORY';
  const system = [persist, 'ohos.permission.WINDOW_TOPMOST', 'ohos.permission.SET_WINDOW_TRANSPARENT'];
  mod.requestPermissions = mod.requestPermissions.filter(item => ![permission, ...system, downloads].includes(item.name));
  mod.requestPermissions.push(...system.map(name => ({ name })));
  mod.requestPermissions.push({ name: downloads, reason: '$string:desktop_download',
    usedScene: { abilities: [mod.mainElement], when: 'inuse' } });
  mod.requestPermissions.push({ name: permission, reason: '$string:desktop_capture',
    usedScene: { abilities: [mod.mainElement], when: 'inuse' } });
  writeFileSync(modulePath, JSON.stringify(config, null, 2));
  for (const [locale, value] of [['base', 'Capture the desktop when you share your screen.'],
    ['zh_CN', '在你主动共享桌面时获取屏幕画面。']]) {
    const element = join(main, 'resources', locale, 'element');
    mkdirSync(element, { recursive: true });
    const temporary = locale === 'zh_CN' ? '该目录仅限本次访问，下次启动请重新选择。' :
      'This folder is available for this session only. Select it again next time.';
    const download = locale === 'zh_CN' ? '将你主动下载的文件保存到下载目录。' :
      'Save the files you download to the Downloads folder.';
    writeFileSync(join(element, 'string.json'), JSON.stringify({ string: [
      { name: 'desktop_capture', value }, { name: 'desktop_folder_temporary', value: temporary },
      { name: 'desktop_download', value: download },
    ] }));
  }
  run('ohpm', ['install'], { cwd: stage });
  run('hvigorw', ['--mode', 'module', '-p', 'module=entry@default', '-p', 'product=default',
    '-p', 'buildMode=release', 'assembleHap', '--no-daemon'], { cwd: stage });
  const hap = join(stage, 'entry/build/default/outputs/default/entry-default-unsigned.hap');
  requireFiles([hap]);
  verifyPcHap(hap, version);
  console.log('HarmonyOS desktop HAP ' + hap);
}
await packageHarmonyDesktop();
