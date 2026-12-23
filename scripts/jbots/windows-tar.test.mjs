import assert from 'node:assert/strict';
import test from 'node:test';
import { configureWindowsTar } from './windows-tar.mjs';

for (const [root, path] of [['SystemRoot', 'Path'], ['SYSTEMROOT', 'PATH'], ['systemroot', 'path'],
  ['WINDIR', 'pAtH'], ['WinDir', 'Path']]) {
  test(`Windows tar: ${root} and ${path}`, () => {
    const env = { [root]: 'D:\\Windows', [path]: 'Git;Node' };
    assert.equal(configureWindowsTar(env), 'D:\\Windows\\System32\\tar.exe');
    assert.equal(env[path], 'D:\\Windows\\System32;Git;Node');
    assert.equal(Object.keys(env).length, 2);
  });
}

test('prefer SystemRoot and reject missing Windows environment', () => {
  const env = { SYSTEMROOT: 'C:\\Windows', windir: 'D:\\Windows', PATH: 'Git' };
  assert.equal(configureWindowsTar(env), 'C:\\Windows\\System32\\tar.exe');
  assert.throws(() => configureWindowsTar({ PATH: 'Git' }), /SystemRoot/);
  assert.throws(() => configureWindowsTar({ SYSTEMROOT: 'C:\\Windows' }), /PATH/);
});
