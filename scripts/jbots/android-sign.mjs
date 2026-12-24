import { execFileSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

// This key is for local debug APKs only. Keep the pin outside the key directory
// so losing that directory cannot silently start a different upgrade chain.
export function signDebug({ input, output, tools }) {
  if (resolve(input) === resolve(output)) throw new Error('Debug signing requires a separate output');
  const root = join(homedir(), '.local/share/jbots-android');
  const dir = join(root, 'signing');
  const pin = join(root, 'debug-cert.sha256');
  const store = join(dir, 'jbots-debug.p12');
  const password = join(dir, 'password');
  const alias = 'jbots-debug';
  const keytool = ['-keystore', store, '-storetype', 'PKCS12', '-alias', alias, '-storepass:file', password];
  const signer = join(tools, 'apksigner');
  const run = (command, args) => execFileSync(command, args, { windowsHide: true, stdio: ['ignore', 'pipe', 'inherit'] });
  const first = !existsSync(dir) && !existsSync(pin);
  if (first) {
    mkdirSync(dir, { mode: 0o700 });
    writeFileSync(password, randomBytes(32).toString('hex') + '\n', { flag: 'wx', mode: 0o600 });
    run('keytool', ['-genkeypair', ...keytool, '-keyalg', 'RSA', '-keysize', '2048', '-validity', '10000',
      '-dname', 'CN=JBots Android Debug,O=JBots']);
    chmodSync(store, 0o600);
  }
  for (const path of [dir, password, store]) {
    const info = lstatSync(path);
    if ((info.mode & 0o077) || !(path === dir ? info.isDirectory() : info.isFile())) {
      throw new Error(`Unsafe debug signing path or permissions: ${path}`);
    }
  }
  const cert = createHash('sha256').update(run('keytool', ['-exportcert', ...keytool])).digest('hex');
  if (first) writeFileSync(pin, cert + '\n', { flag: 'wx', mode: 0o600 });
  if (readFileSync(pin, 'utf8').trim() !== cert) throw new Error('JBots debug certificate changed; restore the original credentials');

  const temp = mkdtempSync(join(dirname(output), '.sign-'));
  try {
    const apk = join(temp, 'signed.apk');
    run(signer, ['sign', '--ks', store, '--ks-key-alias', alias, '--ks-pass', `file:${password}`,
      '--v4-signing-enabled', 'false', '--out', apk, '--in', input]);
    const verified = run(signer, ['verify', '--print-certs', apk]).toString();
    const digests = [...verified.matchAll(/^Signer #\d+ certificate SHA-256 digest: (\w+)$/gm)];
    if (digests.length !== 1 || digests[0][1] !== cert) throw new Error('Unexpected JBots APK signer');
    renameSync(apk, output);
    return cert;
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}
