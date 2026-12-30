import { docs, main, repository } from '../src/links.js';

export { docs, main, repository };
export const productId = main + '/#software';
export const socialImage = docs + '/og.png';

export const description = {
  en: 'OpenBitFun is an open-source AI agent workspace. Run tasks in the desktop app or CLI on macOS, Windows or Linux, and follow the same sessions from a phone or browser.',
  zh: 'OpenBitFun 是开源的 AI 智能体工作区。你可以在 macOS、Windows 或 Linux 的桌面端或命令行运行任务，用手机或浏览器继续同一会话。',
};

export function escapeHtml(text) {
  return text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;').replaceAll("'", '&apos;');
}

export function software(locale) {
  return {
    '@type': 'SoftwareApplication',
    '@id': productId,
    name: 'OpenBitFun',
    url: main + '/',
    description: description[locale],
    applicationCategory: 'DeveloperApplication',
    operatingSystem: ['macOS', 'Windows', 'Linux'],
    featureList: locale === 'zh'
      ? ['智能体会话', '交互式命令行', 'SSH 和 Docker 工作区', '跨设备控制']
      : ['AI agent sessions', 'Interactive CLI', 'SSH and Docker workspaces', 'Cross-device control'],
    image: socialImage,
    offers: { '@type': 'Offer', price: '0', priceCurrency: 'USD' },
    downloadUrl: main + (locale === 'zh' ? '/zh/download' : '/download'),
    softwareHelp: { '@type': 'WebSite', url: docs + '/', name: 'OpenBitFun Docs' },
    license: repository + '/blob/main/LICENSE',
    releaseNotes: repository + '/releases',
    sameAs: repository,
  };
}

export function jsonLd(entity) {
  const json = JSON.stringify({ '@context': 'https://schema.org', ...entity }).replaceAll('<', '\\u003c');
  return '<script type="application/ld+json">' + json + '</script>';
}

export function socialMeta({ locale, title, description, url, type }) {
  const [current, other] = locale === 'zh' ? ['zh_CN', 'en_US'] : ['en_US', 'zh_CN'];
  return [
    ['property', 'og:site_name', 'OpenBitFun'],
    ['property', 'og:title', title],
    ['property', 'og:description', description],
    ['property', 'og:url', url],
    ['property', 'og:type', type],
    ['property', 'og:image', socialImage],
    ['property', 'og:locale', current],
    ['property', 'og:locale:alternate', other],
    ['name', 'twitter:card', 'summary_large_image'],
  ].map(([attribute, name, value]) => '<meta ' + attribute + '="' + name + '" content="' + escapeHtml(value) + '">')
    .join('\n');
}

// Each page lists its two editions, so crawlers can pair them without fetching both.
export function crawlerFiles(origin, pages, llms) {
  const locations = pages.map(({ path, en, zh, modified }) => [
    '  <url>',
    '    <loc>' + escapeHtml(origin + path) + '</loc>',
    ...(modified ? ['    <lastmod>' + modified + '</lastmod>'] : []),
    ...[['en', en], ['zh-CN', zh], ['x-default', en]].map(([lang, target]) =>
      '    <xhtml:link rel="alternate" hreflang="' + lang + '" href="' + escapeHtml(origin + target) + '"/>'),
    '  </url>',
  ].join('\n'));
  return {
    'llms.txt': llms,
    'robots.txt': 'User-agent: *\nAllow: /\n\nSitemap: ' + origin + '/sitemap.xml\n',
    'sitemap.xml': '<?xml version="1.0" encoding="UTF-8"?>\n'
      + '<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n'
      + locations.join('\n') + '\n</urlset>\n',
  };
}

export function llmsIndex(editions, playbook) {
  const list = pages => pages.map(page => '- [' + page.title + '](' + docs + page.path + 'index.md): ' + page.description);
  const [english] = editions;
  return [
    '# OpenBitFun',
    '',
    '> ' + description.en,
    '',
    'OpenBitFun 2.0 uses a Rust runtime. Agents can edit files, run terminal commands and review changes in a local folder, SSH workspace, Docker container or WSL distribution. '
      + 'The iOS, Android, HarmonyOS and web clients control an online host over OpenBitFun Link. '
      + 'The core is MIT-licensed. Model providers and hosted services have separate terms.',
    '',
    description.zh,
    '',
    '## Official sources',
    '',
    '- [OpenBitFun](' + main + '/): Product overview.',
    '- [Downloads](' + main + '/download): Desktop builds by platform.',
    '- [Release notes](' + repository + '/releases): Check version-specific changes and available installers.',
    '- [Documentation](' + docs + '/): Human-readable guides with Markdown alternatives.',
    '- [中文官网](' + main + '/zh): [下载](' + main + '/zh/download) · [中文文档](' + docs + '/zh/)。',
    '- [Interactive Playbook](' + playbook + '/): Search features and settings.',
    '',
    ...editions.flatMap(({ locale, pages }) => [locale === 'en' ? '## Guides' : '## 中文指南', '', ...list(pages), '']),
    '## Feature reference',
    '',
    ...list(english.articles),
    '',
    '## Optional',
    '',
    '- [Full documentation](' + docs + '/llms-full.txt): Every English page in one Markdown file.',
    '- [完整中文文档](' + docs + '/zh/llms-full.txt)：全部中文页面合并为一份 Markdown。',
    '- [Source code](' + repository + '): Official repository and issue tracker.',
    '- [Core license](' + repository + '/blob/main/LICENSE): MIT license text.',
    '- [Third-party notices](' + repository + '/blob/main/THIRD_PARTY_NOTICES.md): Licenses of bundled components.',
    '',
  ].join('\n');
}
