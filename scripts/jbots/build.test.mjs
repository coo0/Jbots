import test from 'node:test';
import assert from 'node:assert/strict';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { plan } from './build.mjs';
import { parseArgs, resolvePackageProduct } from '../desktop-nsh-package-common.mjs';
import { selectedCliPlan } from '../cli-product.mjs';
import { projectNshAppJson } from '../product-customization/projections.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
test('默认产品与 JBots 交替解析时桌面身份和产物隔离', () => {
  const original = resolvePackageProduct();
  const build = plan(['desktop', '--profile', 'release-fast']);
  const options = parseArgs(build.steps[0].slice(1));
  const selected = resolvePackageProduct(options);
  assert.equal(options.profile, 'release-fast');
  assert.equal(original.outDir, join(root, 'target/desktop-nsh'));
  assert.equal(original.identity.productId, 'openbitfun');
  assert.equal(selected.outDir, build.desktop.output);
  assert.notEqual(selected.outDir, original.outDir);
  assert.equal(selected.productEnv.OPENBITFUN_HIDDEN_DATA_DIRECTORY, '.jbots');
  assert.equal(selected.productEnv.CARGO_TARGET_DIR, build.desktop.cargo);
  assert.deepEqual(projectNshAppJson({}, selected.identity), { id: 'com.jbots.desktop', name: 'JBots', window: { title: 'JBots' } });
  assert.deepEqual(resolvePackageProduct().identity, original.identity);
});
test('命令行先准备插件再使用同一份产品定义', () => {
  const { desktop, cli, steps } = plan(['cli']);
  assert.deepEqual(steps[0], ['scripts/prepare-plugin-host.mjs']);
  const selected = selectedCliPlan(steps[1].slice(2), 'build');
  assert.equal(selected.environment.OPENBITFUN_PRODUCT_ID, 'jbots');
  assert.equal(selected.stagedBinaryPath, cli.output);
  assert.equal(cli.binaryName, 'jbots');
  assert.notEqual(cli.cargo, desktop.cargo);
});
test('检查不执行构建，拒绝更换产品和复用旧产物', () => {
  assert.deepEqual(plan(['check']).steps, []);
  for (const args of [['desktop','--skip-build'], ['desktop','--product-config','products/openbitfun/product.jsonc'], ['cli','--product-config=x'], ['desktop','--profile','other']]) {
    assert.throws(() => plan(args), /用法/);
  }
});

test('原生启动器和后端使用同一份品牌，默认构建不注入覆盖', () => {
  const { identity, productEnv } = resolvePackageProduct(parseArgs(plan(['desktop']).steps[0].slice(1)));
  assert.equal(productEnv.OPENBITFUN_PRODUCT_DISPLAY_NAME, identity.displayName);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_BUNDLE_ID, identity.bundleId);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_ICON_PNG, identity.icons.linux);
  assert.equal(productEnv.OPENBITFUN_PRODUCT_TRAY_PNG, join(root, 'products/jbots/icons/tray.png'));
  assert.deepEqual(resolvePackageProduct().productEnv, {});
});
