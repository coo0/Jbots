import { description, docs, escapeHtml, jsonLd, main, repository, socialMeta, software } from './discovery.mjs';
import { renderArticle } from './render.mjs';

// openbitfun.com is a separate single-page app that serves one HTML shell for every route.
// Nginx applies these edits per landing page, so readers without JavaScript get the page's facts.
// An edit whose text is missing from the shell is skipped and the app still starts.
export const shell = {
  lang: '<html lang="en">',
  title: '<title>OpenBitFun — Open Agent System</title>',
  description: 'content="OpenBitFun is an open Agent system powered by a high-performance Rust Runtime, with cross-device control, composable capabilities, and execution Harness profiles."',
  head: '</head>',
  root: '<div id="root">',
};

export function landingPages(locale) {
  const zh = locale === 'zh';
  const t = (en, cn) => zh ? cn : en;
  const prefix = t('', '/zh');
  const guide = slug => docs + prefix + '/' + slug + '/';
  const verify = repository + '/blob/main/docs/verify-downloads' + t('', '.zh-CN') + '.md';
  const editions = route => ({ path: (prefix + route) || '/', en: route || '/', zh: '/zh' + route });
  return [{
    ...editions(''),
    name: locale,
    title: t('OpenBitFun — Open-source AI agent workspace', 'OpenBitFun — 开源 AI 智能体工作区'),
    heading: 'OpenBitFun',
    description: description[locale],
    body: [
      '## ' + t('What you can do', '你可以用它做什么'),
      t([
        '- Edit code, run tests and review changes with an agent in a local folder, on an SSH host, in a Docker container or in WSL.',
        '- Work in the desktop app or the `openbitfun` command line. Both use the same Rust runtime.',
        '- Check progress and answer approval requests from the iOS, Android and HarmonyOS apps or a browser. Control messages are end-to-end encrypted.',
        '- Bring your own model through OpenAI, Anthropic or Gemini API formats. Add tools with MCP servers and Skills.',
      ], [
        '- 让智能体在本机目录、SSH 主机、Docker 容器或 WSL 里修改代码、运行测试、检查改动。',
        '- 使用桌面端或 `openbitfun` 命令行，两者共用同一套 Rust 运行时。',
        '- 在 iOS、Android、鸿蒙应用或浏览器里查看进度、处理审批，控制消息采用端到端加密。',
        '- 通过 OpenAI、Anthropic 或 Gemini 接口格式接入自己的模型，用 MCP 服务器和 Skills 扩展工具。',
      ]).join('\n'),
      '## ' + t('Get started', '开始使用'),
      [
        '- [' + t('Download OpenBitFun', '下载 OpenBitFun') + '](' + main + prefix + '/download)',
        '- [' + t('Desktop quickstart', '桌面端快速上手') + '](' + guide('quickstart') + ')',
        '- [' + t('Command line', '命令行') + '](' + guide('cli') + ')',
        '- [' + t('Working across devices', '跨设备工作') + '](' + guide('remote') + ')',
        '- [' + t('Frequently asked questions', '常见问题') + '](' + guide('faq') + ')',
        '- [' + t('Source code, MIT License', '源代码（MIT 许可）') + '](' + repository + ')',
      ].join('\n'),
    ].join('\n\n'),
  }, {
    ...editions('/download'),
    name: locale + '.download',
    title: t('Download OpenBitFun — Windows, macOS and Linux', '下载 OpenBitFun — Windows、macOS 与 Linux'),
    heading: t('Download OpenBitFun', '下载 OpenBitFun'),
    description: t('Install the OpenBitFun desktop app on macOS, Windows or Linux, or download the command-line tool for terminals and servers.',
      '在 macOS、Windows 或 Linux 上安装 OpenBitFun 桌面端，或下载用于终端和服务器的命令行工具。'),
    body: [
      '## ' + t('Desktop app', '桌面端'),
      t([
        '- macOS: DMG for Apple silicon and Intel.',
        '- Windows: x64 installer.',
        '- Linux: AppImage, deb and rpm packages for x64 and ARM64.',
      ], [
        '- macOS：DMG 安装包，支持 Apple 芯片和 Intel。',
        '- Windows：x64 安装程序。',
        '- Linux：AppImage、deb 和 rpm 安装包，支持 x64 和 ARM64。',
      ]).join('\n'),
      '## ' + t('Command line', '命令行'),
      t('Archives are available for macOS, Windows and Linux. Follow the [CLI guide](' + guide('cli') + ') to install one.',
        '提供 macOS、Windows 和 Linux 压缩包，安装方法见[命令行指南](' + guide('cli') + ')。'),
      '## ' + t('Get the files', '获取安装包'),
      [
        '- [' + t('Latest release on GitHub', 'GitHub 最新版本') + '](' + repository + '/releases/latest)',
        '- [' + t('Verify a download', '校验安装包') + '](' + verify + ')',
        '- [' + t('Desktop quickstart', '桌面端快速上手') + '](' + guide('quickstart') + ')',
      ].join('\n'),
    ].join('\n\n'),
  }].map(page => ({ ...page, locale }));
}

export function landingEdits(page) {
  const { locale, path, en, zh, title, heading, body } = page;
  const link = (attributes, target) => '<link ' + attributes + ' href="' + main + target + '">';
  return [
    ...(locale === 'zh' ? [[shell.lang, '<html lang="zh-CN">']] : []),
    [shell.title, '<title>' + escapeHtml(title) + '</title>\n'
      + socialMeta({ locale, title, description: page.description, url: main + path, type: 'website' })],
    [shell.description, 'content="' + escapeHtml(page.description) + '"'],
    [shell.head, [
      link('rel="canonical"', path),
      link('rel="alternate" hreflang="en"', en),
      link('rel="alternate" hreflang="zh-CN"', zh),
      link('rel="alternate" hreflang="x-default"', en),
      '<link rel="help" href="' + docs + (locale === 'zh' ? '/zh/' : '/') + '">',
      '<link rel="describedby" href="' + main + '/llms.txt">',
      jsonLd(software(locale)),
      shell.head,
    ].join('\n')],
    // The app replaces the contents of its root when it renders.
    [shell.root, shell.root + '<main style="max-width:46rem;margin:0 auto;padding:4rem 1.5rem;line-height:1.7">\n'
      + '<h1>' + escapeHtml(heading) + '</h1>\n<p>' + escapeHtml(page.description) + '</p>\n'
      + renderArticle(body).body + '</main>'],
  ];
}

function nginxString(text) {
  // A quoted Nginx string still interpolates variables, and one parameter must fit its 4 KiB buffer.
  if (text.includes('$')) throw new Error('Unexpected Nginx variable in landing page content');
  const quoted = "'" + text.replaceAll('\\', '\\\\').replaceAll("'", "\\'") + "'";
  if (Buffer.byteLength(quoted) > 4000) throw new Error('Landing page content exceeds the Nginx parameter limit');
  return quoted;
}

export function landingConfig(page) {
  return landingEdits(page).map(edit => 'sub_filter ' + edit.map(nginxString).join(' ') + ';\n').join('');
}
