import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

// One invocation per filter. A successful but empty libtest run (including
// ignored-only matches) cannot validate a contract. Allow empty side targets.
export function rustTestExitCode(status, stdout) {
  if (status !== 0) return status ?? 1;
  return /^test result: ok\. [1-9]\d* passed; 0 failed;/m.test(stdout) ? 0 : 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const result = spawnSync('cargo', ['test', ...args], {
    encoding: 'utf8', windowsHide: true, stdio: ['ignore', 'pipe', 'inherit'],
  });
  if (result.error) throw result.error;
  process.stdout.write(result.stdout);
  process.exitCode = rustTestExitCode(result.status, result.stdout);
  if (result.status === 0 && process.exitCode !== 0) {
    console.error('No passing Rust tests for cargo test', ...args);
  }
}
