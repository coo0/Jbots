# Dependency patches

## xterm 6.1.0-beta.141: respect hidden rendering

`@xterm__xterm@6.1.0-beta.141.patch` backports the render-pause routing from
[xterm PR #6283](https://github.com/xtermjs/xterm.js/pull/6283), reviewed at
`c279844f2a8cfcff9dd3466805d354b634c56223`.

The pinned release's DOM renderer redraws rows directly for selection, blur and
focus changes. This bypasses RenderService's visibility and synchronized-output
gates after an inactive OpenBitFun terminal releases its WebGL renderer. The
patch routes those row redraws through the existing renderer event, checks
visibility again when a queued frame runs, and clears the selection replay flag
before replaying it. Parsing, buffer retention, selection state and overlays,
focus classes, cursor behavior and PTY lifetime retain their existing owners.
Visible DOM row redraws are scheduled through RenderService, as WebGL redraws
already are; this changes scheduling and requires native interaction coverage.

This is not an xterm version upgrade. It does not include the newer upstream
selection-range algorithm from `5c2b19f2c89eef1fb9743746f093bf93264762a2`.
The beta release requires a named `_onRequestRedraw` emitter for the backport;
its prior anonymous emitter already exposed the same public event.

Reproduction uses the npm release's source commit
`8f9045ed882aa663a63935e216501f43d757188d`:

1. Check out that commit in a separate upstream directory and run
   `npm ci --ignore-scripts` with its package lock, including esbuild 0.25.12.
2. Use `src/common/Version.ts` from the published beta package. This is the
   only source difference between that checkout and the published sources.
3. Run `npm run package` before applying changes. Both `lib/xterm.js` and
   `lib/xterm.mjs`, plus both source maps, must match the unpatched npm package
   byte for byte. This control was verified when creating this patch.
4. Apply the two TypeScript source diffs from this patch and run
   `npm run package` again. Remove the trailing `sourceMappingURL` comment from
   the generated UMD bundle (`lib/xterm.js`). Its updated map would exceed the
   repository's 5 MiB limit for the patch, and the original map has stale offsets.
   Keep the generated ESM bundle and its updated map together.
5. Use `pnpm patch @xterm/xterm@6.1.0-beta.141 --edit-dir <staging-directory>`.
   Copy the two changed sources, both bundles, and the ESM map to staging,
   then use `pnpm patch-commit <staging-directory>`. Preserve the workspace's
   existing patch entries. Never modify the shared pnpm store directly.

Both package entry points carry the same source change. The Web UI consumes the
ESM entry point, which retains source-map support.

Run `node --test tests/e2e/scripts/xterm-render-pause.test.mjs` against the
installed package. It checks the actual RenderService source with controlled
frames and observers, including selection replay and synchronized output. It
does not establish actual DOM rendering, OS input or performance. Native
selection and heavy-output verification are documented in
[`tests/e2e/AGENTS.md`](../tests/e2e/AGENTS.md); results and outstanding work are
tracked in the [workload report](../docs/performance/06-workload-residency-baseline-2026-11-05.md).

## NSH `v0.11.1` minimal patches

OpenBitFun pins the official `longbridge/nsh` `v0.11.1` release (GitHub Release
CLI + `crates.io` `=0.11.1` crates) and keeps only product-essential patches
under `patches/nsh-0.11.1/`.

Review of the [0.11.1 release](https://github.com/longbridge/nsh/releases/tag/v0.11.1)
and the published sources led to the following removals.

- macOS keeps a never-shown host window hidden during Dock reopen and handles
  minimized windows ([#7582](https://github.com/longbridge/nsh/pull/7582),
  [#7709](https://github.com/longbridge/nsh/pull/7709)). The upstream AppKit
  test still verifies this with `NSH_DOCK_REOPEN_CHECK_ONLY=1 cargo test
  --locked --test native -- --ignored`.
- The Web encoder omits zero depth rotations for flat motion and retains
  the axes needed by keyframes ([#7996](https://github.com/longbridge/nsh/pull/7996)).
  The player no longer rewrites CSS transforms.
- RichEditor passes unused shortcuts to app bindings
  ([#7917](https://github.com/longbridge/nsh/pull/7917),
  [#7990](https://github.com/longbridge/nsh/pull/7990)). The composer and
  Markdown editor no longer mirror the app's shortcut table. The native
  desktop menu also binds New Session, Settings and Toggle Sidebar to the
  keymap. RichEditor can pass unused keys to the keymap only. The same
  bindings are suspended while recording shortcuts or using Remote Desktop.
- The desktop browser uses `WebViewRef.evaluate` for script results. The old
  macOS timeout did not reproduce on 0.11.1, including off-screen pages.
  OpenBitFun still normalizes JSON completion values and cancels outstanding
  requests when a page closes or navigates. Live views check the full
  serialized result against the native 1 MiB limit and report `tooLarge`
  with page metadata.
- The pinned HarmonyOS adapter now handles keyboard shortcut focus
  ([#90](https://github.com/huacnlee/nsh-platform-harmonyos/pull/90)).

The following fixes shipped upstream and were retired in `v0.11.0`.

- Web input text guard ([longbridge/nsh#5973](https://github.com/longbridge/nsh/pull/5973)).
  The core queues text runs only for text blocks, including after an offscreen
  input returns to view following a resize.
- Desktop `TextView` link-scheme menus, the whole of `base.patch`
  ([longbridge/nsh#6495](https://github.com/longbridge/nsh/pull/6495)). Upstream
  matches local paths with the scheme `"path"`, not an empty string.
- macOS `ShaderEffect` / `Shader` / `GpuView` leaf-boxing fix
  ([longbridge/nsh#6480](https://github.com/longbridge/nsh/pull/6480))
- Windows DirectWrite UTS #51 emoji presentation segmentation
  ([longbridge/nsh#6825](https://github.com/longbridge/nsh/pull/6825))

The desktop and web build scripts use `scripts/nsh-motion-runtime.mjs` to stage
patched copies under `target/nsh-runtime`. The Rust crate archives are verified
against the pinned crates.io release checksums. HarmonyOS uses the commit in
`src/apps/mobile-nsh/nsh.lock`. Update these patches together with the NSH pin
in `scripts/ci/install-nsh.mjs`.

The desktop [QuickJS standard library override](../third_party/quickjs-jit-stdlib/OPENBITFUN-PATCH.md)
is maintained separately. NSH 0.11.1 still requires exactly `quickjs-jit-stdlib`
0.15.3, so the compatibility fix remains necessary.

### Desktop `dev:server` restart exit code (`macos.patch`, `windows.patch`, `linux.patch`)

When running under `pnpm run desktop:dev` (`OPENBITFUN_NSH_DEV_SERVER` set), an
in-app restart request exits with status code `75` so
`scripts/desktop-nsh-dev.mjs` relaunches the runner against the existing dev
server instead of quitting.

### macOS scrollbar placement during layout and animation (`macos.patch`)

NSH 0.11.1 moves a scrollbar inward when a parent clips the scroll view.
Opening a split can leave that offset in place after the pane slides into
view. A resize can also pin the bar before the child gets its final frame.
The patch updates native indicators and pinned bars after placement, once
per affected branch. It skips subtrees without scroll views.

When upgrading, check whether upstream keeps both axes pinned through
ancestor transforms, moves and resizes without a new scroll event. Run the
AppKit test from the repository root on an unlocked Mac with a display.

```sh
runtime=$(node --input-type=module -e 'import { platformSource } from "./scripts/nsh-motion-runtime.mjs"; console.log(platformSource("macos"))')
work=$(mktemp -d)
cp -R "$runtime" "$work/macos"
(cd "$work/macos" && NSH_SCROLLBAR_PINNING_CHECK_ONLY=1 cargo test --locked --test native -- --ignored)
```

### Windows DirectWrite 125% hinting threshold (`windows.patch`)

Upstream `nsh-platform-windows` `0.11.1` switches smoothed text from
`DWRITE_RENDERING_MODE_DEFAULT` to `DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC` at
`scale > 1.01` (125% DPI). Keeping `DWRITE_RENDERING_MODE_DEFAULT` through 125%
(`scale < 1.49`) lets DirectWrite follow TrueType-hinted UI fonts' `gasp` tables
and CJK hinting bytecode (such as `Microsoft YaHei UI` / `Microsoft JhengHei UI`)
at both 100% (96 DPI) and 125% (120 DPI), switching to symmetric antialiasing at
150%+ (144 DPI and above).

### Web runtime (`web.patch`)

The web player releases the compositor layers of small vector icons after 500 ms
at rest ([longbridge/nsh#7995](https://github.com/longbridge/nsh/pull/7995)).
A GPU canvas can read back pixels synchronously inside `toBlob`. The player
yields after 4 ms of work or 32 starts in a frame, whichever comes first.
A single readback can take longer. The canvas stays visible through the
asynchronous read and decode, and returns on the next draw or zoom.
Fractional sizes in points or pixels, animated slots, text and images keep
their canvas. Recheck #7995 when upgrading.

The web player also caches the offset of a clipped scrollbar. As on macOS,
a sliding pane can leave the bar over the text. The patch reads the visible
edges of affected scroll views together after a mount batch, then places the
bars. It follows browser animations that move those views between batches.
Sleeping screens defer measurement until they wake. When upgrading, check
split entry, pane swaps, wake-up and resizing without scrolling.

Verify the web runtime (including upstream's LAN `randomUUID` fix) with:

```sh
node --test scripts/nsh-motion-runtime.test.mjs
```

### Android loopback policy (`android-manifest.rs`)

The stock Android runtime needs no patch. NSH's packaged AppActivity still
lacks the loopback-only network policy of DevActivity. During resource linking,
`scripts/package-mobile-nsh.mjs` attaches the app's `openbitfun_loopback.xml`
for the local Remote Desktop tunnel. Remove the wrapper when NSH supports
that policy for packaged apps without enabling app-wide cleartext traffic.

### HarmonyOS mobile adapter (`harmonyos.patch`)

`harmonyos.patch` applies to the separately locked
[`huacnlee/nsh-platform-harmonyos`](https://github.com/huacnlee/nsh-platform-harmonyos)
adapter at [`ffe4c244`](https://github.com/huacnlee/nsh-platform-harmonyos/commit/ffe4c244dcf343b3effebe80470b0e0a92ae986b). It has two parts.

- OpenBitFun's launcher icon, device types, keyboard resize, fullscreen video
  gesture, and base64 data-URL media fixes.
- A port of the adapter from NSH `0.10` to `0.11.1`, its version included, since
  the adapter retargets an app's `nsh-*` requirements to its own version. It
  adds polygon clip paths and shader transitions that turn around, and moves
  folder picking to file dialogs. Not ported, as OpenBitFun uses neither:
  `sharedResize` content clipping (`MountItem::FrameContent`) and
  `MediaSession`. ArkUI's native clip has no fill rule, so a self-crossing
  `evenodd` polygon is filled nonzero outside a `Scene`. Drop this part when
  the adapter supports NSH `0.11`.

The adapter's library compiles for `aarch64-unknown-linux-ohos` only. Its host
tests cover the packager; run them in a checkout of the locked revision with the
patch applied:

```sh
cargo test --locked --workspace
```
