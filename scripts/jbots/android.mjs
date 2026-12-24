import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from './android/android.mjs';

export { androidEnvironment, androidManifest, runnerEnvironment } from './android/android.mjs';

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) build();
