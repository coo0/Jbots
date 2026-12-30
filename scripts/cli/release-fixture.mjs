// Tiny archives with the same paths and platform split as the signed CLI releases.
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { releaseFiles, releasePlatforms } from '../release-assets.mjs';
import { rustdeskPackageFiles } from '../remote-desktop-package.mjs';

export function makeReleaseArchives(root, version) {
  const expected = new Map();
  const hash = data => createHash('sha256').update(data).digest('hex');
  for (const platform of releasePlatforms) {
    const file = releaseFiles(version, platform).cli;
    const stem = file.replace(/\.(tar\.gz|zip)$/, '');
    const pkg = path.join(root, stem);
    const unit = path.join(pkg, 'resources/openbitfun-rustdesk');
    const windows = platform.os === 'windows';
    const suffix = windows ? '.exe' : '';
    const files = {};
    for (const entry of rustdeskPackageFiles(windows)) {
      const bytes = file + entry + (windows ? '\r\n' : '\n');
      fs.mkdirSync(path.dirname(path.join(unit, entry)), { recursive: true });
      fs.writeFileSync(path.join(unit, entry), bytes);
      files[entry] = hash(bytes);
    }
    fs.writeFileSync(path.join(pkg, 'openbitfun' + suffix), stem);
    expected.set(platform.key, { entrypointSha256: hash(stem), files });
    for (const sidecar of ['.sha256', '.sig', '.sha256.sig']) {
      fs.writeFileSync(path.join(root, file + sidecar), 'fixture');
    }
    if (windows) execFileSync('zip', ['-qr', file, stem], { cwd: root, windowsHide: true });
    else execFileSync('tar', ['-czf', file, stem], { cwd: root, windowsHide: true });
  }
  return expected;
}
