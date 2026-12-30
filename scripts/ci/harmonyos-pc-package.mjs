import { execFileSync } from 'node:child_process';

// On the 2.0.0 line, reserve slots 900–998 for previews and 999 for stable.
const preview = '2.0.0-preview.2';
const previewBase = 200000900;

export function harmonyReleaseVersion(tag, source) {
  const version = tag ? tag.slice(1) : source;
  const projected = version === preview && source === '2.0.0';
  if (tag && (tag !== 'v' + version || (version !== source && !projected))) {
    throw new Error('Tag and source version do not match');
  }
  harmonyVersionCode(version);
  return version;
}

export function harmonyVersionCode(version) {
  if (version === preview) return previewBase + 2;
  const parts = /^([1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-beta\.([1-9]\d*))?$/.exec(version);
  if (!parts) throw new Error('Invalid HarmonyOS desktop version: ' + version);
  const [, major, minor, patch] = parts.map(Number);
  const beta = Number(parts[4] ?? 999);
  const code = ((major * 100 + minor) * 1000 + patch) * 1000 + beta;
  const reserved = code >= previewBase && code < previewBase + 99;
  if (minor >= 100 || patch >= 1000 || (parts[4] && beta >= 999) || reserved || code > 2147483647) {
    throw new Error('HarmonyOS versionCode out of range: ' + version);
  }
  return code;
}

export function verifyPcPackage(summary, files, version) {
  const { app, modules } = summary;
  if (app.bundleName !== 'com.openbitfun.desktop' || app.version.name !== version ||
      app.version.code !== harmonyVersionCode(version)) {
    throw new Error('Unexpected HarmonyOS PC bundle or version');
  }
  const [entry] = modules;
  if (modules.length !== 1 || entry.distro.moduleType !== 'entry' ||
      entry.deviceType.length !== 1 || entry.deviceType[0] !== '2in1') {
    throw new Error('Expected a single HarmonyOS PC entry module');
  }
  for (const library of ['libopenbitfun_desktop_lib.so', 'libnsh_platform_harmonyos.so']) {
    if (!files.includes('libs/arm64-v8a/' + library)) throw new Error('Missing arm64 library: ' + library);
  }
  return entry.apiVersion.compatible;
}

export function verifyPcHap(hap, version) {
  const unzip = (...args) => execFileSync('unzip', args, { windowsHide: true, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
  const { summary } = JSON.parse(unzip('-p', hap, 'pack.info'));
  return verifyPcPackage(summary, unzip('-Z1', hap).split(/\r?\n/), version);
}
