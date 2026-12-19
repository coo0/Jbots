"""Run the compiled JBots desktop against disposable profiles (macOS)."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
RUNNER = ROOT / 'target/desktop-dev/openbitfun-nsh'
TEMPLATES = ROOT / 'src/crates/assembly/core/src/service/bootstrap/templates'
RULE = (TEMPLATES / 'JBOTS.md').read_text().strip()


def launch(profile, label, expected):
    env = dict(os.environ, OPENBITFUN_USER_ROOT=str(profile / 'user'),
               OPENBITFUN_HOME=str(profile / 'home'),
               NSH_APP_DIR=str(ROOT / 'target/desktop-nsh/nsh'))
    data = profile / 'user/data/workspace_data.json'
    old = data.stat().st_mtime_ns if data.exists() else None
    with (profile / f'{label}.log').open('w') as log:
        proc = subprocess.Popen([RUNNER], cwd=ROOT, env=env, stdout=log, stderr=log)
        try:
            for _ in range(120):
                assert proc.poll() is None, (label, proc.returncode)
                if data.exists() and data.stat().st_mtime_ns != old:
                    break
                time.sleep(.25)
            else:
                raise TimeoutError(label)
            time.sleep(2)
            assert proc.poll() is None
            state = json.loads(data.read_text())
            assert state['product_id'] == 'jbots'
            assistants = [w for w in state['workspaces'].values() if w['workspaceKind'] == 'assistant']
            assert len(assistants) == 1, assistants
            workspace = Path(assistants[0]['rootPath'])
            assert workspace == expected, workspace
            assert list(workspace.parent.glob('workspace*')) == [workspace]
            key = state['primary_assistant_key']
            assert key['kind'] == ('built_in' if expected.name == 'workspace' else 'named'), key
            print(label, proc.pid, assistants[0]['id'], key, flush=True)
            return assistants[0]['id']
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=15)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory(prefix='jbots-assistant-') as tmp:
        profile = Path(tmp).resolve()
        ws = profile / 'home/personal_assistant/workspace'
        soul = ws / 'SOUL.md'
        first = launch(profile, 'fresh', ws)
        assert soul.read_text().startswith((TEMPLATES / 'SOUL.md').read_text())
        assert soul.read_text().count(RULE) == 1
        original = soul.read_bytes()
        for i in range(3):
            assert launch(profile, f'restart-{i+1}', ws) == first
            assert soul.read_bytes() == original
        custom = '用户自定义\r\n'.encode()
        soul.write_bytes(custom)
        assert launch(profile, 'custom', ws) == first
        assert soul.read_bytes() == custom
        named = profile / 'named'
        existing = named / 'home/personal_assistant/workspace-existing'
        existing.mkdir(parents=True)
        launch(named, 'reuse', existing)
        assert (existing / 'SOUL.md').read_text().count(RULE) == 1
        print('PASS: single default, stable identity, exact rule, preserved custom SOUL, named fallback')
