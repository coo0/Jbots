import { documentationUrl } from '../src/links.js';
import { resolveRelatedCapabilities } from '../src/playbook-data.js';

function groups(catalog) {
  return catalog.playbook.directoryGroups.map(group => ({
    ...group,
    entries: catalog.capabilities.filter(entry => entry.directoryGroupId === group.id),
  }));
}

export function escapeHtml(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&apos;');
}

function title(entry) {
  return escapeHtml(entry.titleZh) + ' / <span lang="en">' + escapeHtml(entry.titleEn) + '</span>';
}

// The packaged NSH shell has a versioned asset base. Resolve links at the site root.
function links(entries) {
  return '<ul>' + entries.map(entry =>
    '<li><a href="' + escapeHtml(new URL(entry.docsUrl).pathname) + '">' + title(entry) + '</a></li>',
  ).join('\n') + '</ul>';
}

function instructions(entry, zh) {
  const field = key => entry[key + (zh ? 'Zh' : 'En')];
  // Keep literal keyboard shortcuts such as Ctrl+` intact.
  const inline = text => escapeHtml(text).replace(/(?<![⌃+])`([^`\n]+)`/gu, '<code>$1</code>');
  const examples = (key, heading) => field(key)?.length ? [
    '<h2>' + heading + '</h2>',
    '<ul>' + field(key).map(line => '<li>' + inline(line) + '</li>').join('\n') + '</ul>',
  ] : [];
  return [
    '<section lang="' + (zh ? 'zh-CN' : 'en') + '">',
    '<p>' + inline(field('summary')) + '</p>',
    '<h2>' + (zh ? '功能入口' : 'Where to find it') + '</h2>',
    '<p>' + inline(field('entryPath')) + '</p>',
    ...examples('scenarios', zh ? '使用场景' : 'When to use it'),
    ...examples('agentExamples', zh ? '可以这样问智能体' : 'Example prompts'),
    '</section>',
  ].join('\n');
}

export function reader(catalog, entry) {
  return [
    '<main id="playbook-reader">',
    '<nav><a href="/">OpenBitFun Playbook</a><a href="' + documentationUrl('zh', entry?.id) + '">中文文档</a>'
      + '<a lang="en" href="' + documentationUrl('en', entry?.id) + '">English docs</a></nav>',
    '<h1>' + (entry ? title(entry) : 'OpenBitFun Playbook') + '</h1>',
    ...(entry ? [
      instructions(entry, true),
      instructions(entry, false),
      '<h2>相关指南 / <span lang="en">Related guides</span></h2>',
      links(resolveRelatedCapabilities(catalog, entry)),
    ] : [
      '<p>' + escapeHtml(catalog.playbook.hero.subtitleZh) + '</p>',
      '<p lang="en">' + escapeHtml(catalog.playbook.hero.subtitleEn) + '</p>',
      ...groups(catalog).map(group => '<h2>' + title(group) + '</h2>' + links(group.entries)),
    ]),
    '</main>',
  ].join('\n');
}
