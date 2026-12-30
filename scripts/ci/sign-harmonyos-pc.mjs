// Run in a separate release job. No workspace dependencies or build scripts
// are loaded while the Developer ID credentials are in the environment.
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { verifyPcHap } from './harmonyos-pc-package.mjs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

const [input, version, outputDir] = process.argv.slice(2);
if (!input || !version || !outputDir) {
  throw new Error('Expected unsigned HAP, release version and output directory');
}
const hap = resolve(input);
const compatible = verifyPcHap(hap, version);
const tools = join(process.env.OHOS_SDK_NATIVE, '../toolchains/lib');
const signer = join(tools, 'hap-sign-tool.jar');
const packer = join(tools, 'app_packing_tool.jar');
const alias = process.env.HARMONYOS_PC_ALIAS || 'openbitfun-desktop';
const password = process.env.HARMONYOS_PC_PASSWORD;
if (!password || /[\r\n]/.test(password)) throw new Error('Missing or invalid Developer ID password');
const scratch = mkdtempSync(join(tmpdir(), 'harmonyos-sign-'));
try {
  function material(name, file) {
    if (!process.env[name]) throw new Error('Missing ' + name);
    const dest = join(scratch, file);
    writeFileSync(dest, Buffer.from(process.env[name], 'base64'), { mode: 0o600 });
    delete process.env[name];
    return dest;
  }
  const cert = material('HARMONYOS_PC_CERT_BASE64', 'developer.cer');
  const provision = material('HARMONYOS_PC_PROFILE_BASE64', 'release.p7b');
  const store = material('HARMONYOS_PC_P12_BASE64', 'developer.p12');
  delete process.env.HARMONYOS_PC_PASSWORD;
  const read = (cmd, argv) => execFileSync(cmd, argv, { windowsHide: true, encoding: 'utf8' });
  const profile = JSON.parse(read('openssl', ['smime', '-verify', '-noverify', '-inform', 'DER', '-in', provision]));
  if (profile.type !== 'release' || profile['app-distribution-type'] !== 'developer_id' ||
      profile['bundle-info']['bundle-name'] !== 'com.openbitfun.desktop') {
    throw new Error('Expected a matching Developer ID release profile and OpenBitFun PC version');
  }
  const signed = join(scratch, 'Contents/OpenBitFun/entry.hap');
  mkdirSync(dirname(signed), { recursive: true });
  function signAndVerify(source, output, options) {
    const signArgs = ['-jar', signer, 'sign-app', '-mode', 'localSign', '-keyAlias', alias, '-keyPwd', password,
      '-appCertFile', cert, '-profileFile', provision, '-inFile', source, '-signAlg', 'SHA256withECDSA',
      '-keystoreFile', store, '-keystorePwd', password, '-outFile', output, ...options];
    // Keep the password out of process arguments and diagnostic output.
    const argsFile = join(scratch, 'java.args');
    writeFileSync(argsFile, signArgs.map(arg => JSON.stringify(arg)).join('\n') + '\n', { mode: 0o600 });
    const sign = spawnSync('java', ['@' + argsFile], { windowsHide: true, stdio: 'ignore' });
    rmSync(argsFile);
    if (sign.status !== 0) throw new Error('Developer ID signing failed for ' + basename(source));
    const embedded = join(scratch, basename(output) + '.p7b');
    read('java', ['-jar', signer, 'verify-app', '-inFile', output, '-outCertChain', embedded + '.cer',
      '-outProfile', embedded]);
    if (!readFileSync(embedded).equals(readFileSync(provision))) throw new Error('Embedded profile mismatch');
  }
  signAndVerify(hap, signed, ['-compatibleVersion', String(compatible)]);
  const archive = join(scratch, 'installer-unsigned.app');
  read('java', ['-jar', packer, '--mode', 'installer', '--contents', join(scratch, 'Contents'), '--out-path', archive]);
  const verified = join(scratch, 'installer-signed.app');
  signAndVerify(archive, verified, ['-inForm', 'zip']);
  mkdirSync(outputDir, { recursive: true });
  cpSync(verified, join(outputDir, 'OpenBitFun-PC-' + version + '-arm64-signed.app'));
} finally {
  rmSync(scratch, { recursive: true, force: true });
}
