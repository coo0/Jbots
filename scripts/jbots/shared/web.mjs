import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { brotliCompressSync, gzipSync } from 'node:zlib';
import { desktopPackageIdentity } from '../../product-customization/projections.mjs';
import { resolveProductDefinition } from '../../product-customization/resolver.mjs';
import { resolveBundleDir } from '../../write-ui-bundle-manifest.mjs';
import { readServiceEnvironment } from './services.mjs';

const artwork = { mark: 'jbots-mark.png', icon: 'jbots-icon.png' };
const id = 'com.jbots.web';

export function webPolicy(env) {
  const account = Boolean(env.JBOTS_ACCOUNT_URL);
  const links = ['home', 'help', 'feedback', 'repo', 'releases', 'license', 'phone', 'atlas'];
  return {
    ...Object.fromEntries(links.map(key => [key, env[`JBOTS_${key.toUpperCase()}_URL`] || ''])),
    account,
    remote: Boolean(account && env.JBOTS_DIRECTORY_URL && env.JBOTS_RELAY_URL),
    market: Boolean(env.JBOTS_MARKET_URL),
    skills: Boolean(env.JBOTS_SKILLS_URL),
    updates: false,
  };
}

export function createWebEntry(rootDir) {
  const productConfig = join(rootDir, 'products/jbots/product.jsonc');
  const identity = desktopPackageIdentity(resolveProductDefinition({ rootDir, productConfig, member: 'desktop' }));
  if (identity.productId !== 'jbots' || identity.dataNamespace !== 'jbots') throw new Error('Invalid JBots Web identity');
  const policy = webPolicy(readServiceEnvironment(rootDir));
  const icon = identity.icons.linux;
  const mark = join(dirname(icon), 'tray-linux.png');
  const dir = mkdtempSync(join(rootDir, 'src/.jbots-web-'));
  const cleanup = () => rmSync(dir, { recursive: true, force: true });
  try {
    // NSH resolves the manifest, host and assets relative to the entry directory.
    const ui = join(rootDir, 'src/nsh-ui');
    for (const item of ['App.tsx', 'WebApp.tsx', 'src', 'assets', 'genui-kit', 'host.js', 'web', 'tsconfig.json']) {
      cpSync(join(ui, item), join(dir, item), { recursive: true });
    }
    const config = JSON.parse(readFileSync(join(ui, 'nsh.json'), 'utf8'));
    writeFileSync(join(dir, 'nsh.json'), JSON.stringify({ ...config, id, name: identity.displayName, version: identity.version }));
    // Side-effect imports run in dependency order, before WebApp imports App.
    const file = join(dir, 'Entry.tsx');
    writeFileSync(file, 'import "./install";\nimport "./WebApp";\n');
    writeFileSync(join(dir, 'install.ts'), `import { installProductLinks } from "./src/productLinks";
import { setDesktopProductName } from "./src/i18n";
import { setDesktopArtwork } from "./src/productArtwork";
installProductLinks(${JSON.stringify(JSON.stringify(policy))});
setDesktopProductName(${JSON.stringify(identity.displayName)});
setDesktopArtwork(${JSON.stringify(artwork)});
`);
    return { entry: relative(rootDir, file), cleanup, name: identity.displayName, icon, mark };
  } catch (error) {
    cleanup();
    throw error;
  }
}

function writeAsset(file, bytes) {
  writeFileSync(file, bytes);
  writeFileSync(`${file}.br`, brotliCompressSync(bytes));
  if (existsSync(`${file}.gz`)) writeFileSync(`${file}.gz`, gzipSync(bytes));
}

export function applyWebBrand(stagingDir, { name, icon, mark }) {
  const dir = resolveBundleDir(stagingDir);
  const index = join(dir, 'index.html');
  const manifest = join(dir, 'manifest.webmanifest');
  const metadata = JSON.parse(readFileSync(manifest, 'utf8'));
  const title = name.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
  const html = readFileSync(index, 'utf8')
    .replace(/<title>[^<]*<\/title>/i, () => `<title>${title}</title>`)
    .replace('OpenBitFun needs JavaScript.', () => `${title} needs JavaScript.`)
    .replace(/(<script\b[^>]*id="nsh-app"[^>]*>)([^<]+)/, (_, tag, raw) => {
      const app = JSON.parse(raw);
      return tag + JSON.stringify({ ...app, id }).replaceAll('<', '\\u003c');
    })
    .replace(/<link\b[^>]*rel=["'](?:shortcut )?icon["'][^>]*>/gi, '')
    .replace('</head>', `<link rel="icon" type="image/png" href="${artwork.mark}">\n</head>`);
  const icons = [
    { src: artwork.mark, sizes: '64x64', type: 'image/png' },
    { src: artwork.icon, sizes: '1024x1024', type: 'image/png' },
  ];
  writeAsset(join(dir, artwork.mark), readFileSync(mark));
  writeAsset(join(dir, artwork.icon), readFileSync(icon));
  writeAsset(index, html);
  writeAsset(manifest, `${JSON.stringify({ ...metadata, id, name, short_name: name, icons }, null, 2)}\n`);
}
