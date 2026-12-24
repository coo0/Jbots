import { win32 } from 'node:path';

// Unlike process.env on Windows, a spread copy has case-sensitive keys.
export function configureWindowsTar(env) {
  const keys = Object.keys(env);
  const key = name => keys.find(k => k.toLowerCase() === name && env[k]?.trim());
  const root = key('systemroot') ?? key('windir');
  const path = key('path');
  if (!root || !win32.isAbsolute(env[root])) throw new Error('Missing absolute Windows SystemRoot or WINDIR');
  if (!path) throw new Error('Missing Windows PATH');
  const system = win32.join(env[root], 'System32');
  env[path] = `${system};${env[path]}`;
  return win32.join(system, 'tar.exe');
}
