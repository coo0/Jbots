import hashlib
import io
from pathlib import Path
import tempfile
import unittest
import zipfile

from sources import REPO, selection, resolve, unpack

SHA = 'a' * 40
VERSIONS = dict(version='2.0.16', build='16', desktop='2.0.0', fnos='2.0.16')


class Sources(unittest.TestCase):
    def setUp(self):
        self.info = dict(id=42, head_branch='develop', head_sha=SHA, event='workflow_dispatch',
                         repository=dict(full_name=REPO), head_repository=dict(full_name=REPO),
                         path='.github/workflows/jbots-build-all.yml', status='in_progress')
        self.job = dict(name='android / Sign Android', run_attempt=2, conclusion='success',
                        started_at='2026-12-24T00:00:00Z', completed_at='2026-12-24T00:01:00Z')
        self.item = dict(id=77, name='JBots-Android-ARM64-signed-16-2', expired=False,
                         digest='sha256:' + 'b' * 64, created_at='2026-12-24T00:00:59Z')

    def get(self, current=42, key='android'):
        return resolve(key, 42, SHA, (self.info, [self.job], [self.item]), VERSIONS, current)

    def test_overrides(self):
        spec = '{"all":"1@%s","desktop":"2@%s","macos-x64":"3@%s"}' % (SHA, SHA, SHA)
        selected = selection(spec, 42, SHA)
        self.assertEqual([selected[k][0] for k in ('android', 'fnos', 'windows-x64', 'macos-x64')], [1, 1, 2, 3])
        for invalid in ['{"win":"1"}', '{"all":"1@main"}', '{"all":42}', '[]']:
            with self.assertRaises(ValueError):
                selection(invalid, 42, SHA)

    def test_current_and_previous_attempt(self):
        self.assertEqual(self.get()['id'], 77)
        self.info['event'] = 'push'
        self.assertEqual(self.get()['id'], 77)
        with self.assertRaises(ValueError):
            self.get(43)
        self.info.update(status='completed', conclusion='failure')
        self.assertEqual(self.get(43)['id'], 77)
        self.info.update(path='.github/workflows/jbots-android.yml', conclusion='success')
        self.job.update(name='Sign Android')
        self.assertEqual(self.get(43)['id'], 77)

    def test_build_all_top_level_signing(self):
        top = dict(self.job, name='Sign Android')
        self.job['conclusion'] = 'skipped'
        data = self.info, [top, self.job], [self.item]
        self.assertEqual(resolve('android', 42, SHA, data, VERSIONS, 42)['id'], 77)
        for parent, child in [('success', 'success'), ('success', 'failure'), ('failure', 'skipped')]:
            top['conclusion'], self.job['conclusion'] = parent, child
            with self.assertRaises(ValueError):
                resolve('android', 42, SHA, data, VERSIONS, 42)

    def test_legacy_runs_and_pinned_tags(self):
        self.info.update(path='.github/workflows/jbots-android.yml', status='completed', conclusion='success')
        self.job['name'] = 'sign'
        self.assertEqual(self.get(43)['id'], 77)
        self.info.update(path='.github/workflows/jbots-desktop.yml', event='push', head_branch='jbots-build-' + SHA[:12])
        self.job['name'] = 'Package (linux-x64)'
        self.item['name'] = 'jbots-desktop-2.0.0-linux-x64'
        self.assertEqual(self.get(43, 'linux-x64')['id'], 77)
        self.info['head_branch'] = 'jbots-build-' + 'b' * 12
        with self.assertRaises(ValueError):
            self.get(43, 'linux-x64')

    def test_each_native_job(self):
        for key in ('linux-x64', 'macos-arm64', 'macos-x64', 'windows-x64', 'fnos'):
            self.job['name'] = 'fnos / Package fnOS' if key == 'fnos' else f'desktop / Package ({key})'
            self.item['name'] = 'jbots-fnos-2.0.16-x86_64' if key == 'fnos' else f'jbots-desktop-2.0.0-{key}'
            self.assertEqual(self.get(key=key)['artifact'], self.item['name'])

    def test_untrusted_or_stale(self):
        for obj, changes in [(self.info, dict(path='unrelated', head_branch='other', head_sha='c' * 40,
                                              event='pull_request', head_repository=dict(full_name='other'))),
                             (self.job, dict(name='package', run_attempt=3, conclusion='failure')),
                             (self.item, dict(expired=True, created_at='2026-12-23T00:00:59Z',
                                              digest=None, name='internal-candidate-2'))]:
            for key, value in changes.items():
                old, obj[key] = obj[key], value
                with self.subTest(key=key), self.assertRaises(ValueError):
                    self.get()
                obj[key] = old

    def test_mac_artifact_requires_both_native_packages_and_checksums(self):
        with tempfile.TemporaryDirectory() as tmp:
            for arch in ('arm64', 'x64'):
                stem = f'JBots-Desktop-2.0.0-macos-{arch}'
                install, update, sums = f'{stem}.dmg', f'{stem}.app.tar.gz', 'SHA256SUMS'
                for i, names in enumerate(((install, update, sums), (install, sums), (install, update),
                                           (install, update.replace(arch, 'wrong'), sums), (install, update, 'extra'))):
                    buf = io.BytesIO()
                    with zipfile.ZipFile(buf, 'w') as z:
                        for name in names:
                            z.writestr(name, b'fixture')
                    dest = Path(tmp) / f'{arch}-{i}'
                    digest = 'sha256:' + hashlib.sha256(buf.getvalue()).hexdigest()
                    if i:
                        with self.assertRaisesRegex(ValueError, 'Expected macOS DMG'):
                            unpack(buf, dest, digest, expected_names={install, update, sums})
                        self.assertFalse(dest.exists())
                    else:
                        unpack(buf, dest, digest, expected_names={install, update, sums})
                        self.assertEqual({p.name for p in dest.iterdir()}, {install, update, sums})

    def test_archive_digest_and_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            for i, name in enumerate(('JBots.zip', '../bad', 'dir/nested', '/absolute')):
                buf = io.BytesIO()
                with zipfile.ZipFile(buf, 'w') as z:
                    z.writestr(name, b'fixture')
                dest = Path(tmp) / str(i)
                with self.assertRaises(ValueError):
                    unpack(buf, dest, 'wrong')
                digest = 'sha256:' + hashlib.sha256(buf.getvalue()).hexdigest()
                if i:
                    with self.assertRaises(ValueError):
                        unpack(buf, dest, digest)
                else:
                    unpack(buf, dest, digest)
                    self.assertEqual((dest / name).read_bytes(), b'fixture')


if __name__ == '__main__':
    unittest.main()
