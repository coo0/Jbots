#!/usr/bin/env node
import { existsSync, realpathSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { releaseFiles, releasePlatforms } from './release-assets.mjs';

const start = '<!-- openbitfun-downloads:start -->';
const end = '<!-- openbitfun-downloads:end -->';

export function releaseNotes({ repo, tag, version, assets, body = '', partial = false }) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo) || ![`v${version}`, 'nightly'].includes(tag)) {
    throw new Error('Invalid release repository or tag');
  }
  const base = `https://github.com/${repo}/releases/download/${tag}`;
  const names = new Set(assets);
  const rows = [];
  function download(filename, label) {
    if (names.has(filename)) return `[${label}](${base}/${filename})`;
    if (!partial) throw new Error(`Missing release download: ${filename}`);
    return '—';
  }
  for (const platform of releasePlatforms) {
    const { installer, cli } = releaseFiles(version, platform);
    if (partial && !names.has(installer) && !names.has(cli)) continue;
    const format = { macos: 'DMG', windows: 'Installer (.exe)', linux: 'Desktop (.tar.gz)' }[platform.os];
    const archive = platform.os === 'windows' ? 'CLI (.zip)' : 'CLI (.tar.gz)';
    rows.push(`| ${platform.label} | ${download(installer, format)} | ${download(cli, archive)} |`);
  }
  const harmony = `OpenBitFun-PC-${version}-arm64-signed.app.zip`;
  if (names.has(harmony)) {
    rows.push(`| HarmonyOS PC · ARM64 | ${download(harmony, 'Signed installer (.zip)')} · Extract the ZIP and install the .app manually | — |`);
  }
  const android = `OpenBitFun-Mobile-${version}-android.apk`;
  if (names.has(android)) {
    rows.push(`| Android · ARM64 / ARMv7 | ${download(android, 'APK')} | — |`);
  }
  if (!rows.length) throw new Error('No release downloads found');

  // Replace only the managed section. Recognize the hand-written beta.5
  // table on a retry, leaving custom notes and GitHub's changelog intact.
  let notes = body.replaceAll('\r\n', '\n').trim();
  const first = notes.indexOf(start);
  const last = notes.indexOf(end);
  if (first !== -1 || last !== -1) {
    if (first < 0 || last < first) throw new Error('Incomplete downloads markers in release notes');
    notes = (notes.slice(0, first) + notes.slice(last + end.length)).trim();
  } else if (notes.startsWith('## Downloads\n\n**macOS**\n') && notes.includes(`(${base}/`)) {
    notes = notes.replace(/^## Downloads\n[\s\S]*?\n---\n+(?=## What's Changed)/, '');
  }
  const section = [
    start, '## Downloads', '',
    `| System | ${names.has(android) ? 'App' : 'Desktop app'} | Command line (CLI) |`,
    '| --- | --- | --- |',
    ...rows,
  ];
  if (names.has(android) && version === '2.0.0-preview.2') {
    section.push('', '**Android Beta.1 users** · This APK uses a new release certificate. ' +
      'Back up any local app data before uninstalling Beta.1. Uninstalling clears local data. ' +
      'Then install the new APK and sign in again.');
  }
  const links = [`[Verify downloads](https://github.com/${repo}/blob/${tag}/docs/verify-downloads.md)`];
  if (!notes.includes('<!-- openbitfun-mobile-release -->')) {
    const label = names.has(android) ? 'Legacy mobile releases (1.x)' : 'Mobile releases';
    links.push(`[${label}](https://github.com/openBitFun/OpenBitFun-Mobile/releases)`);
  }
  section.push('', links.join(' · '), end);
  if (notes) section.push('', notes);
  return section.join('\n') + '\n';
}

if (existsSync(process.argv[1]) && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const string = { type: 'string' };
  const { values } = parseArgs({ options: {
    repo: string, tag: string, version: string, release: string,
    'assets-dir': string, out: string, partial: { type: 'boolean' },
  } });
  const release = values.release && JSON.parse(readFileSync(values.release, 'utf8'));
  const body = release ? release.body ?? '' : readFileSync(values.out, 'utf8');
  const assets = release
    ? release.assets.filter((asset) => asset.state === 'uploaded').map((asset) => asset.name)
    : readdirSync(values['assets-dir']);
  writeFileSync(values.out, releaseNotes({ ...values, body, assets }));
}
