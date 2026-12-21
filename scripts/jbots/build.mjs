import { spawnSync } from 'node:child_process';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { resolveProductDefinition } from '../product-customization/resolver.mjs';
import { desktopPackageIdentity, productBuildEnvironment } from '../product-customization/projections.mjs';
import { selectedCliPlan } from '../cli-product.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const productConfig = join(root, 'products/jbots/product.jsonc');
const selector = ['--product-config', productConfig];

export function plan([command = 'check', ...args]) {
  const desktop = resolveProductDefinition({ rootDir: root, productConfig, member: 'desktop' });
  const cli = selectedCliPlan(selector, 'build');
  const identity = desktopPackageIdentity(desktop);
  for (const product of [desktop, cli.resolution]) {
    if (product.isDefaultProduct || product.assembly.productId !== 'jbots' || product.assembly.dataNamespace !== 'jbots') {
      throw new Error('产品或数据命名空间不属于 JBots，已停止构建');
    }
  }
  if (identity.bundleId === 'com.openbitfun.desktop') throw new Error('禁止复用上游应用标识');
  const steps = [];
  const linux = ['linux', 'appimage', 'deb'].includes(command);
  if ((command === 'desktop' || linux) && (!args.length || (args.length === 2 && args[0] === '--profile' && ['release', 'release-fast'].includes(args[1])))) {
    if (linux && process.platform !== 'linux') throw new Error('Linux 发行包需要 Linux 构建机');
    steps.push(['scripts/desktop-nsh-package.mjs', ...selector, ...args]);
    if (linux) {
      steps.push(['scripts/jbots/package-linux.sh', command, join(desktop.outputDir, 'desktop-nsh'),
        identity.assemblyDigest, args[1] ?? 'release']);
    }
  } else if (command === 'cli' && !args.length) {
    steps.push(['scripts/prepare-plugin-host.mjs'], ['scripts/cli-product.mjs', 'build', ...selector]);
  } else if (command !== 'check' || args.length) {
    throw new Error('用法：node scripts/jbots/build.mjs check | (desktop|linux|appimage|deb) [--profile release|release-fast] | cli');
  }
  return {
    desktop: { ...identity, output: join(desktop.outputDir, 'desktop-nsh'), cargo: productBuildEnvironment(desktop).CARGO_TARGET_DIR },
    cli: { binaryName: cli.resolution.assembly.binaryName, output: cli.stagedBinaryPath, cargo: cli.environment.CARGO_TARGET_DIR },
    steps,
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const build = plan(process.argv.slice(2));
    console.log(JSON.stringify(build, null, 2));
    for (const args of build.steps) {
      const env = { ...process.env };
      delete env.OPENBITFUN_PREBUILT_UI;
      const result = spawnSync(args[0].endsWith('.sh') ? 'bash' : process.execPath, args, { cwd: root, windowsHide: true, stdio: 'inherit', env });
      if (result.error) throw result.error;
      if (result.status !== 0) { process.exitCode = result.status ?? 1; break; }
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
