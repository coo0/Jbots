import { execFile } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { promisify } from 'node:util';
import { crawlerFiles, docs, main, llmsIndex } from './discovery.mjs';
import { readEdition, markdownFor } from './content.mjs';
import { landingConfig, landingPages } from './landing.mjs';
import { renderPage } from './render.mjs';

const repositoryRoot = path.resolve(import.meta.dirname, '../..');

async function writeFiles(directory, files) {
  await mkdir(directory, { recursive: true });
  await Promise.all(Object.entries(files).map(([name, data]) => writeFile(path.join(directory, name), data)));
}

// Maps each source file to the date of its latest commit. Source archives have no dates.
async function commitDates() {
  const dates = new Map();
  try {
    const { stdout } = await promisify(execFile)('git', ['log', '--format=%x00%cs', '--name-only', '--',
      'website/docs/content', 'docs/interactive-capabilities/capabilities'],
    { cwd: repositoryRoot, windowsHide: true, maxBuffer: 64 * 1024 * 1024 });
    for (const commit of stdout.split('\0').slice(1)) {
      const [date, ...files] = commit.split('\n').filter(Boolean);
      for (const file of files) if (!dates.has(file)) dates.set(file, date);
    }
  } catch (error) {
    process.stderr.write('Building docs without modification dates: ' + error.message + '\n');
  }
  return dates;
}

export async function buildDocs(output, catalog) {
  const dates = await commitDates();
  const editions = await Promise.all(['en', 'zh'].map(locale => readEdition(locale, catalog, dates)));
  const site = path.join(output, 'site');
  const pages = [];
  const llms = llmsIndex(editions, catalog.origin);
  for (const edition of editions) {
    for (const page of [edition.home, ...edition.pages, ...edition.articles]) {
      await writeFiles(path.join(site, page.path), {
        'index.html': renderPage(edition, page, catalog.origin),
        'index.md': markdownFor(page),
      });
      const route = page.path.slice(edition.root.length);
      pages.push({ path: page.path, en: '/' + route, zh: '/zh/' + route, modified: page.modified });
    }
    await writeFiles(path.join(site, edition.root), {
      'llms-full.txt': [edition.home, ...edition.pages, ...edition.articles].map(markdownFor).join('\n'),
    });
  }
  const styles = await Promise.all([
    import.meta.resolve('@openbitfun/design-tokens/tokens.css'),
    import.meta.resolve('@openbitfun/theme-openbitfun/themes.css'),
    './style.css',
  ].map(file => readFile(new URL(file, import.meta.url), 'utf8')));
  await writeFiles(site, {
    ...crawlerFiles(docs, pages, llms),
    'docs.css': styles.join('\n'),
    'mark.png': await readFile(new URL('../../assets/brand/source/openbitfun-app-mark.png', import.meta.url)),
    'og.png': await readFile(new URL('../../png/openbitfun-desktop.png', import.meta.url)),
  });
  const landing = editions.flatMap(({ locale }) => landingPages(locale));
  await writeFiles(path.join(output, 'main'), crawlerFiles(main, landing, llms));
  await writeFiles(path.join(output, 'landing'),
    Object.fromEntries(landing.map(page => [page.name + '.conf', landingConfig(page)])));
  process.stdout.write('Built OpenBitFun Docs with ' + pages.length + ' HTML pages and Markdown equivalents.\n');
}
