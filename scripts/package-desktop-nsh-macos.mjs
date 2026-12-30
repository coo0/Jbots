#!/usr/bin/env node
// Packages the native NSH desktop app and its drag-to-install disk image in
// `target/desktop-nsh/` (OpenBitFun.app and OpenBitFun-Desktop-<version>-macos-<arch>.dmg).
//
// Layout (mirrors what the backend looks for; see `scripts/desktop-nsh-package-common.mjs`):
//   Contents/MacOS/<Name>                            the NSH runner (`openbitfun-nsh`)
//   Contents/MacOS/<binaryName> -> <Name>            the product's legacy executable name
//                                                    (`openbitfun-desktop`, the upgrade bridge)
//   Contents/Frameworks/libopenbitfun_desktop_lib.dylib  the backend, loaded in-process
//   Contents/Helpers/openbitfun-rustdesk             isolated RustDesk host sidecar (Mach-O)
//   Contents/Helpers/openbitfun-rd.app               native OpenBitFun Remote Desktop viewer (.app)
//   Contents/Resources/remote-desktop/rustdesk/{LICENCE,NOTICES.txt}  AGPL-3.0 notices (text only)
//   Contents/Resources/nsh/{bundle.nshc,app.json,assets}  the UI bundle (app.json: product id/name)
//   Contents/Resources/nsh-web/                      the same UI for browsers/phones (OBP)
//   Contents/Resources/resources/{worker_host.js,ext-host/extension-host.js}
//   Contents/Resources/resources/dsh-profile/        DeepSeek Harness bridge
//   Contents/Resources/resources/agent-companion-pets/  built-in companion pet sprites
//
// Usage: node scripts/package-desktop-nsh-macos.mjs [--profile release|release-fast] [--skip-build] [--no-web]
//          [--skip-dmg] [--updater-archive] [--product-config <product.jsonc>]
// `--updater-archive` also writes `<Name>-Desktop-<version>-macos-<arch>.app.tar.gz` (and its
// minisign `.sig` when TAURI_SIGNING_PRIVATE_KEY is set): the native app's in-app update
// package, listed in the release manifest as `platforms["darwin-<arch>-nsh"]`
// (`src/apps/desktop/src/backend_protocol/native_commands/update.rs`). Release builds pass
// TAURI_UPDATER_PUBKEY so the backend verifies packages with the release key.
// Requires Rust 1.97 or newer for the NSH crates.

import { RUSTDESK_NOTICES, verifyMediaPackage } from "./remote-desktop-package.mjs";
import { chmodSync, cpSync, existsSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  backendResources,
  backendEnv,
  cargoOutDir,
  copyResources,
  copyUiBundle,
  dshProfileResource,
  packageTargetTriple,
  parseArgs,
  prepareDesktopPackage,
  preserveLegacyPackages,
  productIcon,
  remoteDesktopResource,
  requireFiles,
  resolvePackageProduct,
  root,
  run,
  runDesktopTargetGc,
  signUpdaterArchive,
  writePackageInfo,
} from "./desktop-nsh-package-common.mjs";
import { desktopPackageFiles } from "./release-assets.mjs";

if (process.platform !== "darwin") {
  console.error("package-desktop-nsh-macos: macOS only");
  process.exit(1);
}

const options = parseArgs();
const target = packageTargetTriple(options.target);
if (!["aarch64-apple-darwin", "x86_64-apple-darwin"].includes(target)) {
  throw new Error(`Unsupported macOS target: ${target}`);
}
const { identity, productEnv, outDir, version } = resolvePackageProduct(options);
const { nshOut, webSite } = await prepareDesktopPackage(outDir, options, productEnv, identity);

const artifact = { appName: identity.fileStem, version, os: "macos", arch: target };
const files = desktopPackageFiles(artifact);
const appName = identity.displayName;
const executable = identity.fileStem;
const app = join(outDir, `${appName}.app`);
const contents = join(app, "Contents");

rmSync(app, { recursive: true, force: true });
for (const dir of ["MacOS", "Frameworks", "Resources/nsh"]) {
  mkdirSync(join(contents, dir), { recursive: true });
}

const backendDir = cargoOutDir(options, backendEnv(productEnv));
const runner = join(cargoOutDir(options, { ...process.env, ...productEnv }), "openbitfun-nsh");
const dylib = join(backendDir, "libopenbitfun_desktop_lib.dylib");
requireFiles([runner, dylib, join(nshOut, "bundle.nshc")]);
cpSync(runner, join(contents, "MacOS", executable));
// Upgrade bridge from the retired Tauri desktop: an installed Tauri build reads
// `platforms["darwin-<arch>"]` and installs this same bundle. Its installer
// (`update_maintenance/macos.rs` of that release) requires
// `Contents/MacOS/<its mainBinaryName>` (`openbitfun-desktop`, the product's
// `binaryName`) and restarts that path, and an existing launch-at-login entry
// points at it, so the legacy name stays as a link to the native runner. A name
// that differs only in case is already the runner on macOS's case-insensitive volumes.
if (identity.binaryName.toLowerCase() !== executable.toLowerCase()) {
  symlinkSync(executable, join(contents, "MacOS", identity.binaryName));
}
cpSync(dylib, join(contents, "Frameworks/libopenbitfun_desktop_lib.dylib"));
copyUiBundle(nshOut, join(contents, "Resources/nsh"), identity);

const jbots = identity.productId === "jbots";
const remoteDesktop = jbots ? null : remoteDesktopResource({ target });
copyResources(
  [
    ...backendResources({
      webSite,
      dshProfile: dshProfileResource(),
      // On macOS, Apple's Nested Code rules (TN2206) require helper executables and nested
      // `.app` bundles to live under `Contents/Helpers/`, keeping `Contents/Resources/` code-free.
      remoteDesktop: null,
    }),
    [productIcon(identity, "macos"), "AppIcon.icns"],
  ],
  join(contents, "Resources"),
);

const helpersDir = join(contents, "Helpers");
if (remoteDesktop) {
  const [rdSrc, rdDest] = remoteDesktop;
  const noticesDst = join(contents, "Resources", rdDest);
  mkdirSync(helpersDir, { recursive: true });
  mkdirSync(noticesDst, { recursive: true });
  const helperBinDst = join(helpersDir, "openbitfun-rustdesk");
  cpSync(join(rdSrc, "openbitfun-rustdesk"), helperBinDst);
  chmodSync(helperBinDst, 0o755);
  for (const appName of ["openbitfun-rd.app", "RustDesk.app"]) {
    const clientAppSrc = join(rdSrc, "client", appName);
    if (existsSync(clientAppSrc)) {
      cpSync(clientAppSrc, join(helpersDir, appName), {
        recursive: true,
        verbatimSymlinks: true,
      });
      break;
    }
  }
  for (const notice of RUSTDESK_NOTICES) {
    cpSync(join(rdSrc, notice), join(noticesDst, notice));
  }
  const versionStamp = join(rdSrc, ".version");
  if (existsSync(versionStamp)) {
    cpSync(versionStamp, join(noticesDst, ".version"));
  }
}

verifyMediaPackage(join(contents, "MacOS"), {
  resources: join(contents, "Resources"),
  helpers: helpersDir,
  windows: false,
});

const xml = value => String(value).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key><string>en</string>
	<key>CFBundleExecutable</key><string>${xml(executable)}</string>
	<key>CFBundleIdentifier</key><string>${xml(identity.bundleId)}</string>
	<key>CFBundleName</key><string>${xml(appName)}</string>
	<key>CFBundleDisplayName</key><string>${xml(appName)}</string>
	<key>CFBundleIconFile</key><string>AppIcon</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>${version}</string>
	<key>CFBundleVersion</key><string>${version}</string>
	<key>CFBundleSupportedPlatforms</key><array><string>MacOSX</string></array>
	<key>LSMinimumSystemVersion</key><string>14.0</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSPrincipalClass</key><string>NSApplication</string>
	<key>NSLocalNetworkUsageDescription</key><string>${xml(appName)} uses the local network to connect directly to your devices for ${jbots ? "sessions and file transfers" : "remote desktop, input and file transfers"}.</string>
	<key>NSMicrophoneUsageDescription</key><string>${xml(appName)} uses the microphone for voice input and local speech transcription.</string>
</dict>
</plist>
`;
writeFileSync(join(contents, "Info.plist"), plist);
for (const [locale, purpose] of [
  ["zh-Hans", jbots ? "使用本地网络直连你的设备，访问会话和传输文件。" : "使用本地网络直连你的设备，传输远程画面、键鼠操作和文件。"],
  ["zh-Hant", jbots ? "使用區域網路直接連線至你的裝置，存取工作階段及傳輸檔案。" : "使用區域網路直接連線至你的裝置，傳輸遠端畫面、鍵盤與滑鼠操作及檔案。"],
]) {
  const localized = join(contents, "Resources", `${locale}.lproj`);
  mkdirSync(localized, { recursive: true });
  writeFileSync(
    join(localized, "InfoPlist.strings"),
    `"NSLocalNetworkUsageDescription" = ${JSON.stringify(`${appName} ${purpose}`)};\n`,
  );
}

// Ad hoc signature for local runs; release signing and notarization belong to the release pipeline.
// Sign nested helper Mach-O binaries and bundles bottom-up first so `codesign --verify --deep --strict` passes.
if (existsSync(helpersDir)) {
  run("bash", [
    "-euo",
    "pipefail",
    "-c",
    `
      root="$1"
      while IFS= read -r -d '' candidate; do
        file -b "$candidate" | grep -q 'Mach-O' || continue
        codesign --force --sign - "$candidate"
      done < <(find "$root" -type f -print0)
      while IFS= read -r nested; do
        [[ -z "$nested" ]] && continue
        codesign --force --sign - "$nested"
      done < <(find "$root" -mindepth 1 \\( -name '*.framework' -o -name '*.app' -o -name '*.xpc' -o -name '*.appex' \\) -type d | awk '{ print length($0), $0 }' | sort -rn | cut -d' ' -f2-)
    `,
    "_",
    helpersDir,
  ]);
}
run("codesign", ["--force", "--deep", "--sign", "-", app]);
writePackageInfo(app, { ...options, identity, version, executable: `Contents/MacOS/${executable}` });
console.log(`packaged ${app}`);

if (!process.argv.includes("--skip-dmg")) {
  const dmg = join(outDir, files.installer);
  const extras = identity.isDefaultProduct ? [join(root, "src/apps/desktop/dmg-extras")] : [];
  run("bash", [join(root, "scripts/macos/create-dmg.sh"), app, dmg, ...extras]);
  preserveLegacyPackages(outDir, artifact);
  console.log(`packaged ${dmg}`);
}

if (options.updaterArchive) {
  const archive = join(outDir, files.updater);
  rmSync(archive, { force: true });
  run("tar", ["-czf", archive, "-C", outDir, `${appName}.app`], { env: { ...process.env, COPYFILE_DISABLE: "1" } });
  // JBots signs the verified archive separately in its release pipeline.
  const signature = jbots ? null : signUpdaterArchive(archive);
  preserveLegacyPackages(outDir, artifact, "updater");
  console.log(`updater archive ${archive}${signature ? ` (signature ${signature})` : " (unsigned)"}`);
}

if (!options.skipBuild) {
  runDesktopTargetGc({ profile: options.profileDir, target: options.target, productEnv });
}
