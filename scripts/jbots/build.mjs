import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { resolveProductDefinition } from '../product-customization/resolver.mjs';
import { desktopPackageIdentity, productBuildEnvironment } from '../product-customization/projections.mjs';
import { selectedCliPlan } from '../cli-product.mjs';
import { runLimitedBuild, runSteps } from './limits.mjs';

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
  } else if (command === 'android' && !args.length) {
    if (process.platform !== 'linux' || process.arch !== 'x64') throw new Error('Android 调试包需要 Linux x86_64');
    steps.push(['scripts/jbots/android.mjs']);
  } else if (command === 'fnos' && !args.length) {
    if (process.platform !== 'linux' || process.arch !== 'x64') throw new Error('飞牛打包需要 Linux x86_64');
    steps.push(['scripts/jbots/package-fnos.sh']);
  } else if (command === 'cli' && !args.length) {
    steps.push(['scripts/prepare-plugin-host.mjs'], ['scripts/cli-product.mjs', 'build', ...selector]);
  } else if (command === 'release' && args.length === 1 && args[0] === 'collect') {
    steps.push(['scripts/jbots/release/collect.mjs']);
  } else if (command !== 'check' || args.length) {
    throw new Error('用法：node scripts/jbots/build.mjs check | (desktop|linux|appimage|deb) [--profile release|release-fast] | android | fnos | cli | release collect');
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
    if (build.steps.length) {
      const limited = process.platform === 'linux' && ['scripts/desktop-nsh-package.mjs', 'scripts/jbots/package-fnos.sh', 'scripts/jbots/android.mjs'].includes(build.steps[0][0]);
      process.exitCode = limited ? runLimitedBuild(build.steps, root) : runSteps(build.steps, { cwd: root });
    }
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
