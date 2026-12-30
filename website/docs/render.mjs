import { Marked } from 'marked';
import { escapeShortcuts } from './content.mjs';
import { docs, main, repository, escapeHtml as html, jsonLd, socialMeta, software, productId } from './discovery.mjs';

export function renderArticle(source) {
  const sections = [];
  const markdown = new Marked({
    gfm: false,
    walkTokens(token) {
      if (token.type === 'html' || token.type === 'image'
        || (token.type === 'link' && !/^(https:\/\/|\/(?!\/))/u.test(token.href))) {
        throw new Error('Unsupported documentation markup: ' + token.raw);
      }
    },
    renderer: {
      heading({ text, depth }) {
        if (depth !== 2) throw new Error('Expected a second-level section heading: ' + text);
        const id = text.toLowerCase().replace(/[^\p{Letter}\p{Number}]+/gu, '-').replace(/^-|-$/gu, '');
        sections.push({ id, text });
        return '<h2 id="' + id + '"><a href="#' + id + '">' + html(text) + '</a></h2>\n';
      },
    },
  });
  return { body: markdown.parse(escapeShortcuts(source)), sections };
}

// Each FAQ section is one question followed by its complete answer.
function questions(source) {
  return source.split(/^## /mu).slice(1).map(section => {
    const [question, ...answer] = section.split('\n');
    return {
      '@type': 'Question', name: question,
      acceptedAnswer: { '@type': 'Answer', text: renderArticle(answer.join('\n')).body.trim() },
    };
  });
}

export function renderPage(edition, page, playbook) {
  const { locale, root, t, home, pages } = edition;
  const { body, sections } = renderArticle(page.body);
  const lang = t('en', 'zh-CN');
  const enPath = '/' + page.path.slice(root.length);
  const zhPath = '/zh' + enPath;
  const url = docs + page.path;
  const title = page === home ? home.title : page.title + ' · ' + home.title;
  const site = main + t('', '/zh');
  const isReference = enPath.startsWith('/reference/');
  const nav = [home, ...pages].map(item => {
    const current = item === page ? ' aria-current="page"' : '';
    return '<a href="' + item.path + '"' + current + '>' + html(item === home ? t('Overview', '概览') : item.title) + '</a>';
  }).join('\n');
  const anchors = sections.map(({ id, text }) => '<a href="#' + id + '">' + html(text) + '</a>').join('\n');
  const entity = page === home ? software(locale) : {
    '@type': page.questions ? 'FAQPage' : 'TechArticle',
    headline: page.title, description: page.description, url, inLanguage: lang, dateModified: page.modified,
    about: { '@id': productId }, isPartOf: { '@type': 'WebSite', name: 'OpenBitFun Docs', url: docs + '/' },
    publisher: { '@type': 'Organization', name: 'OpenBitFun', url: main + '/' },
    ...(page.questions && { mainEntity: questions(page.body) }),
  };

  return `<!doctype html>
<html lang="${lang}" data-openbitfun-design-system-root>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${html(title)}</title>
<meta name="description" content="${html(page.description)}">
${socialMeta({ locale, title, description: page.description, url, type: page === home ? 'website' : 'article' })}
<link rel="canonical" href="${url}">
<link rel="alternate" hreflang="en" href="${docs + enPath}">
<link rel="alternate" hreflang="zh-CN" href="${docs + zhPath}">
<link rel="alternate" hreflang="x-default" href="${docs + enPath}">
<link rel="alternate" type="text/markdown" href="${url}index.md">
<link rel="describedby" href="${docs}/llms.txt">
<link rel="icon" href="/mark.png">
<link rel="stylesheet" href="/docs.css">
${jsonLd(entity)}
</head>
<body>
<a class="skip" href="#main">${t('Skip to content', '跳到正文')}</a>
<header>
  <div class="bar">
    <a class="brand" href="${root}"><img src="/mark.png" width="30" height="30" alt="">OpenBitFun <span>/</span> ${t('Docs', '文档')}</a>
    <a class="desktop" href="${playbook}/">Playbook</a>
    <a class="desktop" href="${repository}">GitHub</a>
    <a lang="${t('zh-CN', 'en')}" href="${t(zhPath, enPath)}">${t('中文', 'English')}</a>
    <a class="download" href="${site}/download">${t('Download', '下载')}</a>
  </div>
</header>
<div class="layout">
  <nav class="sidebar" aria-label="${home.title}">
    <p>${t('Documentation', '使用文档')}</p>
    ${nav}
    <p>${t('Resources', '相关资源')}</p>
    <a href="${main + t('/', '/zh')}">${t('Official website', '官网')} ↗</a>
    <a href="${playbook}/">Playbook ↗</a>
    <a href="${repository}/releases">${t('Releases', '版本记录')} ↗</a>
  </nav>
  <details class="mobile"><summary>${t('Browse docs', '浏览文档')}</summary><nav>${nav}</nav></details>
  <main id="main"${page === home ? ' class="overview"' : ''}>
    <div class="meta">
      <a href="${isReference ? root + 'reference/' : root}">${isReference ? t('Reference', '功能参考') : 'OpenBitFun 2.0'}</a>
      <a href="${page.path}index.md">Markdown ↓</a>
    </div>
    <h1>${html(page.title)}</h1>
    <p class="intro">${html(page.description)}</p>
    ${body}
    ${page.modified ? `<p class="modified">${t('Updated', '更新于')} <time datetime="${page.modified}">${page.modified}</time></p>` : ''}
    <footer><a href="${root}">${home.title}</a><a href="/llms.txt">llms.txt</a><a href="${repository}">GitHub ↗</a></footer>
  </main>
  <nav class="outline" aria-label="${t('On this page', '本页内容')}"><p>${t('On this page', '本页内容')}</p>${anchors}</nav>
</div>
</body>
</html>
`;
}
