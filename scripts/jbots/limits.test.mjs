import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import test from 'node:test';
import { runLimitedBuild } from './limits.mjs';

const userScope = process.platform === 'linux' && existsSync(`/run/user/${process.getuid()}/systemd/private`);
test('受限构建的子进程不能从另一目录并编，完成后自动释放锁', { skip: !userScope }, () => {
  const url = new URL('./limits.mjs', import.meta.url).href;
  const nested = `import { runLimitedBuild } from ${JSON.stringify(url)};
    console.log('locked');
    process.exitCode = runLimitedBuild([['-e', 'console.log("unexpected")']], ${JSON.stringify(process.cwd())}) === 75 ? 0 : 1;`;
  const result = spawnSync(process.execPath, ['--input-type=module', '-e',
    `import { runLimitedBuild } from ${JSON.stringify(url)};
     process.exitCode = runLimitedBuild([['--input-type=module', '-e', ${JSON.stringify(nested)}]], ${JSON.stringify(tmpdir())});`],
  { encoding: 'utf8', windowsHide: true, timeout: 10000 });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, /已有 JBots 受限构建正在运行/);
  assert.equal(result.stdout, 'locked\n');
  assert.equal(runLimitedBuild([['-e', 'process.exit(0)']], process.cwd()), 0);
});
