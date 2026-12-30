# OpenBitFun Playbook and Docs

OpenBitFun Playbook (<https://playbook.openbitfun.com>) is the bilingual (`zh-CN` / `en-US`) user handbook for OpenBitFun's features and settings.

It consumes `../docs/interactive-capabilities/capabilities.json`, generated from `../src/shared/interactive-capabilities/catalog.json` via `pnpm run capabilities:generate` — sharing the same semantic source of truth as in-app Global Search (`⌘K`) and the `OpenBitFunControl` agent tool while presenting warm, task-oriented guidance for human readers.

The directory and guide views live in `src/nsh/` and share controls from `@openbitfun/nsh-ui`. The browser host owns URL history, catalog loading, site preferences, and clipboard access. The static build keeps individual HTML entry points and metadata for the directory and every guide, with one shared NSH browser runtime.

## Official documentation

[OpenBitFun Docs](https://docs.openbitfun.com/) and its [Chinese edition](https://docs.openbitfun.com/zh/) are an independent static site. Each page has complete HTML, an equivalent `index.md`, a canonical URL and links to the other language. The articles link back to the corresponding interactive Playbook guides. Neither format needs client JavaScript.

Edit the introductory guides in `docs/content/{en,zh}/`. Use a single H1, a blank line, a plain-text introduction and H2 sections. Keep both editions in sync. The reference directory and articles come from the same generated catalog as Playbook. Product identity, JSON-LD and the two hosts' crawler files live in `docs/discovery.mjs`.

## Architecture & UX Highlights

- **Task-Oriented Functional Directory**: Organizes features and settings into practical workflow groups in pedagogical order, paired with a 5-step Quick Start path and real-world scenario guides on the home page.
- **Additive Playbook Schema Support**: Consumes optional `catalog.playbook` (`hero`, `gettingStarted`, `scenarios`, `directoryGroups`), per-capability guide metadata (`directoryGroupId`, `order`, `entryPathZh/En`, `shortcut`, `highlightsZh/En`, `scenariosZh/En`, `tipsZh/En`, `relatedIds`), and per-item `descriptionZh/En`, with built-in fallbacks when fields are omitted.
- **In-Page Quick Jump (`⌘K` / `Ctrl+K`)**: Opens an instant bilingual search modal from any page without losing reading context, and deep-links matched sub-capabilities (`?focus=<itemId>#item-<itemId>`).
- **Canonical Theme Governance**: Consumes `@openbitfun/design-tokens` and `@openbitfun/theme-openbitfun` (`System`, `Light`, `Dark`) with zero raw color literals or token fallbacks.

## Commands

Run `pnpm install` from the workspace root before building. The site build uses the same pinned NSH CLI as the desktop application and installs it when needed.

```bash
pnpm run capabilities:generate
pnpm run website:dev
pnpm run website:test
pnpm run website:build
pnpm --dir website run docs:build
pnpm --dir website run docs:preview
pnpm run theme:color-audit:website
```

`website:build` builds both sites. `docs:build` builds only the docs and landing pages without packaging NSH. `docs:preview` serves the docs at <http://127.0.0.1:4175/>.

## Immutable Release Deployment

The Playbook build emits `dist/release.json` containing an immutable `releaseId` hashed from the catalog digest, website sources, design tokens, theme CSS, and brand assets. Deploy each `dist/` output into an immutable `releases/<releaseId>/` directory and atomically repoint the `current` symlink.

### Docs and landing pages

Publish `website/docs/dist/` as a separate versioned release. Keep the release root private and expose only these outputs.

| Output | Use |
| --- | --- |
| `site/` | Document root for the docs host. Serve directory indexes, redirect page paths to their trailing slash, return 404 for missing paths, and map `.md` to `text/markdown; charset=utf-8`. |
| `main/` | Serve only `/llms.txt`, `/robots.txt` and `/sitemap.xml` from here on the main host, ahead of the SPA fallback. |
| `landing/*.conf` | Nginx `sub_filter` includes for the home and download pages in each language. They set the language, title, description, social and product metadata, and put a readable summary in the app root. |

The main site is a separate single-page app that serves one HTML shell for every route. For Nginx with `http_sub_module`, use its existing document root and scope each include to exactly one route. Leave the shared HTML shell and asset rules intact. The app replaces the summary when it renders. Page content lives in `docs/landing.mjs`, together with the shell text that the edits match. If the main site changes that text, Nginx skips the edit without an error, so update `shell` and publish the docs again. The following example assumes a dedicated main host and shows the English home page. Repeat the exact location for `/zh` (`zh.conf`), `/download` (`en.download.conf`) and `/zh/download` (`zh.download.conf`).

```nginx
location = / {
    try_files /index.html =404;
    include /srv/example-docs/current/landing/en.conf;
}
location = /zh/          { return 301 https://example.com/zh$is_args$args; }
location = /download/    { return 301 https://example.com/download$is_args$args; }
location = /zh/download/ { return 301 https://example.com/zh/download$is_args$args; }
location = /index.html {
    # The SPA fallback also reaches this file. Redirect only direct requests.
    if ($request_uri ~ ^/index\.html) { return 301 https://example.com/$is_args$args; }
}
location = /llms.txt   { root /srv/example-docs/current/main; charset utf-8; }
location = /robots.txt { root /srv/example-docs/current/main; charset utf-8; }
location = /sitemap.xml { root /srv/example-docs/current/main; }
```

`sub_filter` needs an uncompressed upstream response. Nginx can still compress its own output. Test the configuration with `nginx -t` and reload Nginx after switching releases, since it reads includes at configuration time. Then request all four landing pages and check that each has its own title, one canonical link and a `main` element, and that the app still starts. Check that other routes still return the original shell. To roll back, restore the previous symlink and reload after validation.

Build from a full Git clone. Modification dates in the pages and sitemaps come from the latest commit of each source file.
