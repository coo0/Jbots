import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { readRelease } from './read-version.mjs';

export const release = readRelease(fileURLToPath(new URL('../../../', import.meta.url)));

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  for (const key of ['version', 'channel', 'desktop', 'android', 'build', 'fnos']) {
    console.log(`${key}=${release[key]}`);
  }
}
