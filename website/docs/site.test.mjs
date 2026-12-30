import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { JSDOM } from 'jsdom';
import { readEdition } from './content.mjs';
import { jsonLd } from './discovery.mjs';
import { landingConfig, landingEdits, landingPages, shell } from './landing.mjs';
import { renderPage } from './render.mjs';

const cwd = path.resolve(import.meta.dirname, '..');
execFileSync(process.execPath, ['scripts/build.mjs', '--docs'], { cwd, windowsHide: true });
const catalog = JSON.parse(readFileSync(path.join(cwd, '../docs/interactive-capabilities/capabilities.json'), 'utf8'));
const output = path.join(import.meta.dirname, 'dist');
const read = file => readFileSync(path.join(output, file), 'utf8');
const { DOMParser } = new JSDOM().window;
const parser = new DOMParser();
const html = source => parser.parseFromString(source, 'text/html');
const main = 'https://openbitfun.com';
const docs = 'https://docs.openbitfun.com';
assert.ok(statSync(path.join(output, 'site/og.png')).isFile());
const landing = ['/', '/zh', '/download', '/zh/download'];
const guides = ['quickstart/', 'cli/', 'remote/', 'faq/', 'reference/'];
const references = new Map(catalog.capabilities.map(entry => ['reference/' + entry.id + '/', entry]));
const routes = ['', ...guides, ...references.keys()];
const playbook = new Set([catalog.origin + '/', ...catalog.capabilities.map(entry => entry.docsUrl)]);
const editions = [
  { locale: 'en', lang: 'en', root: '/' },
  { locale: 'zh', lang: 'zh-CN', root: '/zh/' },
];

function checkLink(href, base, document) {
  const url = new URL(href, base);
  assert.equal(url.protocol, 'https:', href);
  if (url.origin === catalog.origin) assert.ok(playbook.has(url.origin + url.pathname), href);
  if (url.origin === main && landing.includes(url.pathname)) return;
  if (url.origin !== docs && url.origin !== main) return;
  const file = url.pathname.endsWith('/') ? url.pathname + 'index.html' : url.pathname;
  const target = path.join(output, url.origin === docs ? 'site' : 'main', file);
  assert.ok(statSync(target, { throwIfNoEntry: false })?.isFile(), base + ' links to missing ' + href);
  if (href.startsWith('#')) assert.ok(document.getElementById(decodeURIComponent(url.hash.slice(1))), base + href);
}

function schema(document) {
  assert.equal(document.querySelectorAll('script').length, 1);
  const entity = JSON.parse(document.querySelector('script[type="application/ld+json"]').textContent);
  assert.equal(entity['@context'], 'https://schema.org');
  return entity;
}

test('both hosts publish complete sitemaps and point readers to the same Markdown guides', () => {
  const paths = editions.flatMap(({ root }) => routes.map(route => root + route));
  for (const [folder, origin, pages] of [['site', docs, paths], ['main', main, landing]]) {
    const sitemap = parser.parseFromString(read(folder + '/sitemap.xml'), 'application/xml');
    assert.equal(sitemap.documentElement.namespaceURI, 'http://www.sitemaps.org/schemas/sitemap/0.9');
    const urls = Array.from(sitemap.querySelectorAll('url > loc'), el => el.textContent);
    assert.deepEqual(urls.sort(), pages.map(route => origin + route).sort());
    for (const entry of sitemap.querySelectorAll('url')) {
      const alternates = Array.from(entry.getElementsByTagNameNS('http://www.w3.org/1999/xhtml', 'link'));
      assert.deepEqual(alternates.map(link => link.getAttribute('hreflang')), ['en', 'zh-CN', 'x-default']);
      const targets = alternates.map(link => link.getAttribute('href'));
      assert.ok(targets.includes(entry.querySelector('loc').textContent) && targets.every(url => urls.includes(url)));
    }
    const robots = read(folder + '/robots.txt');
    assert.match(robots, /User-agent: \*\s+Allow: \//u);
    assert.ok(robots.includes('Sitemap: ' + origin + '/sitemap.xml'));
  }
  const llms = read('site/llms.txt');
  assert.equal(llms, read('main/llms.txt'));
  assert.match(llms, /^# OpenBitFun\n\n> /u);
  for (const { root } of editions) {
    for (const guide of guides) assert.ok(llms.includes('](' + docs + root + guide + 'index.md)'));
  }
  for (const id of references.keys()) assert.ok(llms.includes('](' + docs + '/' + id + 'index.md)'), id);
  for (const { root } of editions) {
    const full = read('site' + root + 'llms-full.txt');
    for (const route of routes) assert.ok(full.includes(read('site' + root + route + 'index.md')), root + route);
  }
  for (const [, href] of llms.matchAll(/\]\(([^)]+)\)/gu)) checkLink(href);
});

test('landing pages give readers without JavaScript the page facts and leave the app in place', () => {
  const app = '<script type="module" src="/assets/app.js"></script>';
  const source = '<!doctype html>\n' + shell.lang + '<head>' + app + '<meta name="description" ' + shell.description + '>'
    + shell.title + shell.head + '<body>' + shell.root + '</div></body></html>';
  for (const { locale, lang, root } of editions) {
    for (const page of landingPages(locale)) {
      const edits = landingEdits(page);
      const document = html(edits.reduce((text, [from, to]) => {
        assert.equal(text.split(from).length, 2, from);
        return text.replace(from, () => to);
      }, source));
      const url = main + page.path;
      assert.equal(document.documentElement.lang, lang);
      assert.equal(document.title, page.title);
      assert.equal(document.querySelector('meta[name="description"]').content, page.description);
      assert.equal(document.querySelector('meta[property="og:url"]').content, url);
      assert.equal(document.querySelectorAll('link[rel="canonical"]').length, 1);
      assert.equal(document.querySelector('link[rel="canonical"]').href, url);
      assert.equal(document.querySelector('link[hreflang="en"]').href, main + page.en);
      assert.equal(document.querySelector('link[hreflang="zh-CN"]').href, main + page.zh);
      assert.equal(document.querySelector('link[rel="help"]').href, docs + root);
      const product = JSON.parse(document.querySelector('script[type="application/ld+json"]').textContent);
      assert.deepEqual(product, schema(html(read('site' + root + 'index.html'))));
      assert.ok(document.head.innerHTML.includes(app));
      const content = document.querySelector('#root > main');
      assert.ok(content.querySelector('h1') && content.textContent.includes(page.description));
      for (const link of document.querySelectorAll('a[href], link[href]')) checkLink(link.getAttribute('href'), url, document);

      const config = read('landing/' + page.name + '.conf');
      assert.equal(config, landingConfig(page));
      const strings = Array.from(config.matchAll(/'((?:[^'\\]|\\[^])*)'/gu), ([, text]) => text.replace(/\\([^])/gu, '$1'));
      assert.deepEqual(strings, edits.flat());
    }
  }
  assert.throws(() => landingConfig({ ...landingPages('en')[0], title: '$host' }), /Nginx variable/u);
  assert.throws(() => landingConfig({ ...landingPages('en')[0], title: 'x'.repeat(4096) }), /parameter limit/u);
});

for (const { locale, lang, root } of editions) {
  test(lang + ' pages expose static content, canonical metadata and a shared product identity', () => {
    const product = schema(html(read('site' + root + 'index.html')));
    assert.equal(product['@type'], 'SoftwareApplication');
    assert.equal(product.name, 'OpenBitFun');
    assert.equal(product['@id'], main + '/#software');
    assert.equal(product.url, main + '/');
    assert.equal(product.softwareHelp.url, docs + '/');
    assert.equal(product.applicationCategory, 'DeveloperApplication');
    assert.deepEqual(product.operatingSystem, ['macOS', 'Windows', 'Linux']);
    assert.equal(product.downloadUrl, main + root + 'download');
    for (const route of routes) {
      const url = docs + root + route;
      const directory = 'site' + root + route;
      const page = html(read(directory + 'index.html'));
      const markdown = read(directory + 'index.md');
      const title = page.querySelector('h1').textContent;
      const entity = schema(page);
      assert.equal(page.documentElement.lang, lang, url);
      assert.ok(title && page.title.includes(title) && page.querySelector('main h2'), url);
      assert.ok(markdown.startsWith('# ' + title + '\n') && markdown.includes('\n## '), url);
      assert.ok(entity.description && page.querySelector('main').textContent.includes(entity.description), url);
      assert.equal(page.querySelector('meta[name="description"]').content, entity.description, url);
      assert.equal(page.querySelector('link[rel="canonical"]').href, url);
      assert.equal(page.querySelector('meta[property="og:url"]').content, url);
      assert.equal(page.querySelector('meta[property="og:image"]').content, docs + '/og.png');
      assert.equal(page.querySelector('link[type="text/markdown"]').href, url + 'index.md');
      assert.equal(page.querySelector('link[rel="describedby"]').href, docs + '/llms.txt');
      for (const other of editions) {
        assert.equal(page.querySelector('link[hreflang="' + other.lang + '"]').href, docs + other.root + route);
      }
      if (!route) assert.deepEqual(entity, product);
      else {
        assert.equal(entity['@type'], route === 'faq/' ? 'FAQPage' : 'TechArticle', url);
        if (route === 'faq/') {
          const headings = Array.from(page.querySelectorAll('main h2'), heading => heading.textContent);
          assert.deepEqual(entity.mainEntity.map(item => item.name), headings);
          for (const { acceptedAnswer } of entity.mainEntity) assert.ok(page.querySelector('main').innerHTML.includes(html(acceptedAnswer.text).body.innerHTML));
        }
        assert.equal(entity.dateModified, page.querySelector('main time')?.dateTime, url);
        assert.equal(entity.inLanguage, lang, url);
        assert.equal(entity.url, url);
        assert.equal(entity.headline, title);
        assert.equal(entity.about['@id'], product['@id']);
      }
      if (route === 'reference/') {
        for (const { id } of catalog.capabilities) assert.ok(markdown.includes('](' + url + id + '/index.md)'), id);
      }
      const entry = references.get(route);
      if (entry) {
        const language = locale === 'zh' ? 'Zh' : 'En';
        assert.equal(entity.description, entry['summary' + language].replaceAll('`', ''), url);
        assert.ok(markdown.includes(entry['entryPath' + language].replaceAll('`', '')) ||
          markdown.replaceAll('\\`', '`').includes(entry['entryPath' + language]), url);
        for (const option of entry.options) assert.ok(markdown.includes(option['title' + language]), option.id);
        const source = 'docs/interactive-capabilities/capabilities/' + entry.id + '.md';
        assert.ok(statSync(path.join(cwd, '..', source)).isFile(), source);
        for (const href of [entry.docsUrl, 'https://github.com/openBitFun/OpenBitFun/blob/main/' + source]) {
          assert.ok(page.querySelector('main a[href="' + href + '"]'), href);
          assert.ok(markdown.includes('](' + href + ')'), href);
        }
      }
      for (const link of page.querySelectorAll('[href],[src]')) checkLink(link.getAttribute('href') ?? link.src, url, page);
      for (const [, href] of markdown.matchAll(/\]\(([^)]+)\)/gu)) checkLink(href, url, page);
    }
  });
}

test('document text cannot close JSON-LD or inject active Markdown', async () => {
  const value = '</script><script>unexpected()</script>';
  assert.equal(schema(html(jsonLd({ description: value }))).description, value);
  const edition = await readEdition('en', catalog);
  for (const body of ['<script>unexpected()</script>', '[link](javascript:unexpected)']) {
    assert.throws(() => renderPage(edition, { ...edition.home, body }, catalog.origin), /Unsupported documentation markup/u);
  }
});
