import assert from 'node:assert/strict';

const targets = [
  ['darwin-aarch64-nsh', 'macos-arm64', 'app.tar.gz'],
  ['darwin-x86_64-nsh', 'macos-x64', 'app.tar.gz'],
  ['linux-x86_64-nsh', 'linux-x64', 'AppImage'],
  ['windows-x86_64-nsh', 'windows-x64', 'zip'],
];
const setup = ['windows-x64', 'exe'];

export const isNativeArchive = name => name.endsWith('.app.tar.gz');
export const hasNativeArchives = record => record.files.some(file => isNativeArchive(file.name));
export const releaseUrl = (tag, name) => `https://github.com/coo0/Jbots/releases/download/${tag}/${name}`;

function filename(version, platform, kind) {
  const desktop = `JBots-Desktop-${version}`;
  if (kind === 'AppImage') return `JBots-${version}-x86_64.AppImage`;
  if (kind === 'zip') return `${desktop}-windows-x64-portable.zip`;
  return `${desktop}-${platform}.${kind}`;
}

// The three shared packages use the exact signed metadata from preview.json.
// Only the two macOS archives supply independent metadata.
export function nativePayload(preview, archive) {
  const { version, tag, assets } = preview;
  assert(/^\d+\.\d+\.\d+$/.test(version) && tag === `jbots-v${version}`, 'Invalid desktop release tag');
  const entry = (platform, kind) => {
    const name = filename(version, platform, kind);
    const url = releaseUrl(tag, name);
    const file = kind === 'app.tar.gz' ? archive(platform, name, url) : assets.find(a => a.name === name && a.platform === platform);
    assert(file && (kind === 'app.tar.gz' || file.version === version), `Missing desktop package: ${name}`);
    const { signature, sha256, size } = file;
    assert(typeof signature === 'string' && signature.length > 0 && signature.length <= 5464 &&
      Buffer.from(signature, 'base64').toString('base64') === signature, `Invalid desktop signature: ${name}`);
    assert(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256) &&
      Number.isSafeInteger(size) && size > 0 && size <= 512 * 1024 * 1024, `Invalid desktop metadata: ${name}`);
    return { url, signature, sha256, size };
  };
  const platforms = Object.fromEntries(targets.map(([target, ...args]) => [target, entry(...args)]));
  platforms['windows-x86_64-nsh'].setup = entry(...setup);
  return { version, platforms };
}

export function validateNativePayload(data, preview) {
  assert.equal(data.version, preview.version, 'Desktop manifest version differs from preview');
  const expected = nativePayload(preview, (platform, _name, url) => {
    const target = targets.find(([, host]) => host === platform)[0];
    const file = data.platforms?.[target];
    assert.equal(file?.url, url, 'Unexpected macOS archive URL');
    return file;
  });
  assert.deepEqual(data, expected, 'Desktop manifest does not match preview packages');
  return data;
}

export function nativeArchives(data) {
  return targets.filter(([, , kind]) => kind === 'app.tar.gz').map(([target, platform, kind]) => ({
    name: filename(data.version, platform, kind), ...data.platforms[target],
  }));
}
