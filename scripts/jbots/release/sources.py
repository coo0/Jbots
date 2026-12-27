"""Resolve trusted per-platform Actions outputs. Never execute downloaded files."""
from datetime import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
import zipfile

REPO = 'coo0/Jbots'
DESKTOP = ('linux-x64', 'windows-x64', 'macos-arm64', 'macos-x64')


def require(ok, message):
    if not ok:
        raise ValueError(message)


def selection(spec, current, sha):
    overrides = json.loads(spec or '{}')
    keys = (*DESKTOP, 'android', 'fnos')
    require(type(overrides) is dict and overrides.keys() <= {'all', 'desktop', *keys}, 'Unknown platform')
    result = {}
    for key in keys:
        default = overrides.get('all', f'{current}@{sha}')
        if key in DESKTOP:
            default = overrides.get('desktop', default)
        value = overrides.get(key, default)
        require(isinstance(value, str) and re.fullmatch('[1-9][0-9]*@[0-9a-f]{40}', value), f'Expected run@sha for {key}')
        run, commit = value.split('@')
        result[key] = (int(run), commit)
    return result


def resolve(key, run, sha, data, versions, current):
    info, jobs, artifacts = data
    kind = 'desktop' if key in DESKTOP else key
    combined = info['path'] == '.github/workflows/jbots-build-all.yml'
    branch = info['head_branch']
    tagged = (not combined and kind == 'desktop' and info['event'] == 'push' and
              branch in {f'jbots-build-{sha[:12]}', f"jbots-v{versions['desktop']}", f"jbots-v{versions['version']}"})
    if key == 'windows-x64' and not combined and info['event'] == 'push':
        tagged |= branch == f'jbots-build-windows-{sha[:12]}'
    require(info['repository']['full_name'] == info['head_repository']['full_name'] == REPO and
            info['id'] == run and info['head_sha'] == sha and (branch == 'develop' or tagged) and
            info['event'] in ('workflow_dispatch', 'push') and
            (combined or info['path'] == f'.github/workflows/jbots-{kind}.yml'), 'Untrusted build')
    if run == current:
        require(combined and branch == 'develop', 'Only build-all can reuse the current run')
    else:
        require(info['status'] == 'completed' and (info['conclusion'] == 'success' or
                ((combined or kind == 'desktop') and info['conclusion'] == 'failure')), 'Incomplete build')
    name = {'android': 'Sign Android', 'fnos': 'Package fnOS'}.get(key, f'Package ({key})')
    # Before I2 the dedicated signing/packaging jobs used their job IDs as names.
    labels = {name}
    if not combined and kind != 'desktop':
        labels.add('sign' if kind == 'android' else 'package')
    matches = [j for j in jobs if j['name'].split(' / ')[-1] in labels]
    # Build All signs at the top level; its candidate-only child skips signing.
    if combined and key == 'android' and any(j['name'] == name for j in matches):
        matches = [j for j in matches if not (j['name'] == 'android / Sign Android' and j['conclusion'] == 'skipped')]
    require(len(matches) == 1 and matches[0]['conclusion'] == 'success', f'No successful job for {key}')
    job = matches[0]
    expected = {'android': f"JBots-Android-ARM64-signed-{versions['build']}-{job['run_attempt']}",
                'fnos': f"jbots-fnos-{versions['fnos']}-x86_64"}.get(key, f"jbots-desktop-{versions['desktop']}-{key}")
    found = [a for a in artifacts if a['name'] == expected]
    require(len(found) == 1, f'Missing or ambiguous artifact: {expected}')
    a = found[0]
    require(not a['expired'] and datetime.fromisoformat(job['started_at']) <= datetime.fromisoformat(a['created_at']) <= datetime.fromisoformat(job['completed_at']) and
            re.fullmatch('sha256:[0-9a-f]{64}', a.get('digest') or ''), 'Expired, stale or unsigned artifact record')
    return dict(run=run, sha=sha, artifact=expected, id=a['id'], digest=a['digest'])


def unpack(archive, dest, digest, *, expected_names=None):
    archive.seek(0)
    require('sha256:' + hashlib.file_digest(archive, 'sha256').hexdigest() == digest, 'Artifact digest mismatch')
    with zipfile.ZipFile(archive) as z:
        entries = z.infolist()
        names = {item.filename for item in entries}
        require(1 <= len(entries) <= 3 and len(names) == len(entries), 'Unexpected file count or duplicate entry')
        if expected_names is not None:
            require(names == expected_names, 'Expected macOS DMG, native update tar and SHA256SUMS')
        for item in entries:
            require(re.fullmatch('[a-zA-Z0-9][a-zA-Z0-9_.-]*', item.orig_filename) and
                    stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG) and
                    0 < item.file_size < 2**31, 'Invalid entry')
        dest.mkdir()
        for item in entries:
            with z.open(item) as src, (dest / item.filename).open('xb') as out:
                shutil.copyfileobj(src, out)


def main():
    env = os.environ
    require(env['GITHUB_REPOSITORY'] == REPO and env['GITHUB_REF'] == 'refs/heads/develop', 'Not develop')
    current, sha = int(env['GITHUB_RUN_ID']), env['GITHUB_SHA']
    versions = dict(line.split('=', 1) for line in subprocess.check_output(
        ['node', 'scripts/jbots/release/version.mjs'], text=True).splitlines())
    cache, sources = {}, {}
    root = Path('jbots-artifacts')
    root.mkdir()
    api = ['gh', 'api', '--hostname', 'github.com']
    for key, (run, commit) in selection(env.get('SOURCES'), current, sha).items():
        if run not in cache:
            subprocess.run(['git', 'merge-base', '--is-ancestor', commit, sha], check=True)
            base = f'repos/{REPO}/actions/runs/{run}'
            info, jobs, artifacts = [json.loads(subprocess.check_output([*api, base + suffix]))
                                     for suffix in ('', '/jobs?filter=latest&per_page=100', '/artifacts?per_page=100')]
            cache[run] = info, jobs['jobs'], artifacts['artifacts']
        record = resolve(key, run, commit, cache[run], versions, current)
        expected_names = None
        if key.startswith('macos-'):
            stem = f"JBots-Desktop-{versions['desktop']}-{key}"
            expected_names = {f'{stem}.dmg', f'{stem}.app.tar.gz', 'SHA256SUMS'}
        with tempfile.TemporaryFile() as f:
            subprocess.run([*api, f"repos/{REPO}/actions/artifacts/{record['id']}/zip"], stdout=f, check=True)
            unpack(f, root / record['artifact'], record['digest'], expected_names=expected_names)
        sources[key] = record
    Path('sources.json').write_text(json.dumps(sources, indent=2) + '\n')


if __name__ == '__main__':
    main()
