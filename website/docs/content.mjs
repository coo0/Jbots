import { readFile } from 'node:fs/promises';
import { description, docs, main, repository } from './discovery.mjs';

const guideSlugs = ['quickstart', 'cli', 'remote', 'faq'];

function page(path, markdown) {
  const [heading, , intro, , ...body] = markdown.trim().split(/\r?\n/u);
  if (!heading.startsWith('# ') || !intro || !body.length) throw new Error('Missing title, summary or content in ' + path);
  return { path, title: heading.slice(2), description: intro, body: body.join('\n') };
}

export async function readEdition(locale, catalog, dates = new Map()) {
  const zh = locale === 'zh';
  const root = zh ? '/zh/' : '/';
  const t = (en, cn) => zh ? cn : en;
  const field = (entry, key) => entry[key + (zh ? 'Zh' : 'En')];
  const reference = root + 'reference/';
  const guides = await Promise.all(guideSlugs.map(async slug => {
    const file = 'content/' + locale + '/' + slug + '.md';
    return {
      ...page(root + slug + '/', await readFile(new URL(file, import.meta.url), 'utf8')),
      modified: dates.get('website/docs/' + file),
      questions: slug === 'faq',
    };
  }));

  const entries = new Map(catalog.capabilities.map(entry => [entry.id, entry]));
  const link = entry => '[' + field(entry, 'title') + '](' + reference + entry.id + '/)';
  const topics = catalog.playbook.directoryGroups.map(group => [
    '## ' + field(group, 'title'),
    '',
    ...catalog.capabilities.filter(entry => entry.directoryGroupId === group.id)
      .sort((a, b) => a.order - b.order).map(entry => '- ' + link(entry)),
  ].join('\n'));
  const directory = {
    path: reference,
    title: t('Features and settings', '功能与设置'),
    description: t('Find a control, follow the steps and check related settings.', '按主题查找功能入口、操作步骤和相关设置。'),
    body: topics.join('\n\n'),
  };
  const articles = catalog.capabilities.map(entry => {
    if (!/^[a-z][a-z0-9.-]*$/u.test(entry.id)) throw new Error('Invalid reference path ' + entry.id);
    const explain = item => '**' + field(item, 'title') + '**\n\n' + field(item, 'description');
    return {
      path: reference + entry.id + '/',
      title: field(entry, 'title'),
      description: field(entry, 'summary').replaceAll('`', ''),
      modified: dates.get('docs/interactive-capabilities/capabilities/' + entry.id + '.md'),
      body: [
        '## ' + t('Where to find it', '功能入口'),
        field(entry, 'entryPath'),
        '## ' + t('Steps', '操作步骤'),
        field(entry, 'steps').map((step, i) => (i + 1) + '. ' + step).join('\n'),
        '## ' + t('What you can do', '功能说明'),
        ...entry.items.map(explain),
        ...(entry.options.length ? ['## ' + t('Configurable options', '可配置项'), ...entry.options.map(explain)] : []),
        '## ' + t('Tips', '使用建议'),
        field(entry, 'tips').map(tip => '- ' + tip).join('\n'),
        '## ' + t('Related guides', '相关指南'),
        [...entry.relatedIds.map(id => '- ' + link(entries.get(id))),
          '- [OpenBitFun Playbook](' + entry.docsUrl + ')',
          '- [' + t('Source on GitHub', '在 GitHub 上查看原文') + '](' + repository
            + '/blob/main/docs/interactive-capabilities/capabilities/' + entry.id + '.md)'].join('\n'),
      ].join('\n\n'),
    };
  });

  const pages = [...guides, directory];
  const home = {
    path: root,
    title: t('OpenBitFun Docs', 'OpenBitFun 文档'),
    description: description[locale],
    body: [
      '## ' + t('Start here', '从这里开始'),
      ...pages.map(guide => '- [' + guide.title + '](' + guide.path + ')\n\n  ' + guide.description),
      '## ' + t('Where tasks run', '任务在哪里执行'),
      t('Desktop and CLI hosts use the same Rust runtime to run agents, keep session history and handle approvals. A workspace can be a local folder, an SSH host, a Docker container or a WSL distribution. File operations and terminal commands run in that workspace.',
        '桌面端和 CLI 使用同一套 Rust 运行时执行任务、保存会话历史和处理审批。工作区可以是本机目录、SSH 主机、Docker 容器或 WSL 发行版。文件操作和终端命令在所选工作区执行。'),
      t('The iOS, Android and HarmonyOS apps and the [web client](https://super.openbitfun.com/) use OpenBitFun Link to control an online computer. Keep that computer running while you switch devices.',
        'iOS、Android、鸿蒙应用和[浏览器端](https://super.openbitfun.com/)通过 OpenBitFun Link 控制在线电脑。切换设备时，请让执行任务的电脑保持运行。'),
      '## ' + t('Downloads and source', '下载与源码'),
      [
        '- [' + t('Download OpenBitFun', '下载 OpenBitFun') + '](' + main + (zh ? '/zh' : '') + '/download)',
        '- [' + t('Release notes', '版本发布记录') + '](' + repository + '/releases)',
        '- [' + t('Source code', '源代码') + '](' + repository + ') · [MIT](' + repository + '/blob/main/LICENSE)',
      ].join('\n'),
    ].join('\n\n'),
  };
  return { locale, t, root, home, pages, articles };
}

// A literal backtick in the terminal shortcut must not start an inline code span.
export function escapeShortcuts(text) {
  return text.replaceAll('Ctrl+`', 'Ctrl+\\`').replaceAll('⌃`', '⌃\\`');
}

export function markdownFor(page) {
  const source = '# ' + page.title + '\n\n' + page.description + '\n\n' + page.body;
  return escapeShortcuts(source).replace(/\]\((\/[^)]*?\/)\)/gu, '](' + docs + '$1index.md)') + '\n\n'
    + '[OpenBitFun Docs](' + docs + page.path + ')\n';
}
