import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { runInNewContext } from 'node:vm';

import { findMatchingNsh, NSH_VERSION } from './ci/install-nsh.mjs';
import {
  applyPatch,
  installedWebSource,
  isInstalledComponentCurrent,
  webRuntimeEnv,
} from './nsh-motion-runtime.mjs';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const PATCH_DIR = `patches/nsh-${NSH_VERSION.slice(1)}`;

const SAMPLE_PATCH = [
  '--- a/sample.rs',
  '+++ b/sample.rs',
  '@@ -1,3 +1,4 @@',
  ' fn main() {',
  '-    println!("old");',
  '+    println!("new");',
  '+    println!("extra");',
  ' }',
  '',
].join('\n');

test('applyPatch normalizes CRLF patch files when patching LF sources', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-nsh-patch-'));
  try {
    const stage = path.join(dir, 'stage');
    const target = path.join(stage, 'sample.rs');
    mkdirSync(stage, { recursive: true });
    writeFileSync(target, 'fn main() {\n    println!("old");\n}\n');

    const crlfPatch = path.join(dir, 'change.patch');
    writeFileSync(crlfPatch, SAMPLE_PATCH.replace(/\n/g, '\r\n'));

    applyPatch(stage, crlfPatch);

    const patched = readFileSync(target, 'utf8');
    assert.equal(patched, 'fn main() {\n    println!("new");\n    println!("extra");\n}\n');
    assert.equal(patched.includes('\r'), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('applyPatch reports the failing patch path on mismatch', () => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-nsh-patch-fail-'));
  try {
    const stage = path.join(dir, 'stage');
    mkdirSync(stage, { recursive: true });
    writeFileSync(path.join(stage, 'sample.rs'), 'fn other() {}\n');

    const patch = path.join(dir, 'mismatch.patch');
    writeFileSync(patch, SAMPLE_PATCH);

    assert.throws(() => applyPatch(stage, patch), (error) => {
      assert.match(String(error?.message), /mismatch\.patch/);
      return true;
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('isInstalledComponentCurrent detects missing, stale, corrupt, and matching NSH components', (t) => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-nsh-component-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const runtimeDir = path.join(dir, 'runtime');
  const componentsDir = path.join(dir, 'components');
  mkdirSync(runtimeDir, { recursive: true });

  assert.equal(isInstalledComponentCurrent(runtimeDir, 'web', '0.10.0'), false);

  // Present runtime without components/<name>.json (source build or custom NSH_RUNTIME).
  mkdirSync(path.join(runtimeDir, 'web'), { recursive: true });
  assert.equal(isInstalledComponentCurrent(runtimeDir, 'web', '0.10.0'), true);

  // Matching release record.
  mkdirSync(componentsDir, { recursive: true });
  writeFileSync(path.join(componentsDir, 'web.json'), JSON.stringify({ version: '0.10.0', commit: 'abc' }));
  assert.equal(isInstalledComponentCurrent(runtimeDir, 'web', '0.10.0'), true);

  // Stale release record from previous NSH version.
  writeFileSync(path.join(componentsDir, 'web.json'), JSON.stringify({ version: '0.9.0', commit: 'old' }));
  assert.equal(isInstalledComponentCurrent(runtimeDir, 'web', '0.10.0'), false);

  // Corrupt record.
  writeFileSync(path.join(componentsDir, 'web.json'), '{invalid');
  assert.equal(isInstalledComponentCurrent(runtimeDir, 'web', '0.10.0'), false);
});

test('a partial or outdated web component is not reused, and explicit NSH_RUNTIME never falls back', t => {
  const dir = mkdtempSync(path.join(tmpdir(), 'openbitfun-web-source-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const runtime = path.join(dir, 'runtime');
  const web = path.join(runtime, 'web');
  mkdirSync(path.join(web, 'browser'), { recursive: true });
  for (const file of ['nsh.js', 'browser/standard.js', 'browser/bootstrap.js', 'nsh-browser.wasm']) {
    writeFileSync(path.join(web, file), 'fixture');
  }
  assert.equal(installedWebSource(runtime, false), web);
  assert.equal(installedWebSource(runtime, true), null);
  assert.throws(() => installedWebSource(runtime, true, true), /NSH_RUNTIME.*nsh-dev.wasm/);
  writeFileSync(path.join(web, 'nsh-dev.wasm'), 'fixture');
  assert.equal(installedWebSource(runtime, true), web);
  mkdirSync(path.join(dir, 'components'));
  writeFileSync(path.join(dir, 'components/web.json'), '{"version":"0.9.0"}');
  assert.equal(installedWebSource(runtime, false), null);
  assert.equal(installedWebSource(runtime, false, true), web);
});

test('.gitattributes pins patch files and patches/ assets to LF', () => {
  const checked = [
    `${PATCH_DIR}/web.patch`,
    `${PATCH_DIR}/macos.patch`,
    `${PATCH_DIR}/windows.patch`,
    `${PATCH_DIR}/linux.patch`,
    `${PATCH_DIR}/harmonyos.patch`,
    'patches/@xterm__xterm@6.1.0-beta.141.patch',
  ];
  const output = execFileSync('git', ['check-attr', 'text', 'eol', '--', ...checked], {
    cwd: ROOT,
    encoding: 'utf8',
    windowsHide: true,
  });
  for (const file of checked) {
    assert.match(output, new RegExp(`${file.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}: text: set`));
    assert.match(output, new RegExp(`${file.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}: eol: lf`));
  }
});

function hasWebRuntime(development = false) {
  const nsh = findMatchingNsh();
  const wasm = development ? 'nsh-dev.wasm' : 'nsh-browser.wasm';
  const runtime = nsh && (process.env.NSH_RUNTIME || path.resolve(path.dirname(realpathSync(nsh.binary)), '../runtime'));
  return Boolean(runtime && existsSync(path.join(runtime, 'web', 'browser', 'bootstrap.js')) && existsSync(path.join(runtime, 'web', wasm)));
}

test('packaged NSH can generate turn ids on both HTTP LAN and secure origins', t => {
  if (!hasWebRuntime(false)) {
    return t.skip('NSH web component is not installed');
  }
  const staged = webRuntimeEnv(process.env).NSH_RUNTIME;
  const bootstrap = readFileSync(path.join(staged, 'web', 'browser', 'bootstrap.js'), 'utf8');
  for (const secure of [false, true]) {
    const crypto = { getRandomValues: globalThis.crypto.getRandomValues.bind(globalThis.crypto) };
    if (secure) crypto.randomUUID = function () { assert.equal(this, crypto); return 'native'; };
    let modules;
    runInNewContext(bootstrap, {
      crypto, atob, btoa, Blob, File, URL, URLSearchParams, TextEncoder, TextDecoder, performance,
      setTimeout, clearTimeout, setInterval, clearInterval, queueMicrotask,
      __nsh_browser_bootstrap: host => { modules = host.createStandard(); },
    });
    const generator = modules.get('crypto').randomUUID;
    if (secure) {
      assert.equal(generator(), 'native');
    } else {
      // As in realm.js, expose the shim on the same Crypto instance.
      crypto.randomUUID = generator;
      const first = crypto.randomUUID();
      assert.match(first, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
      assert.notEqual(crypto.randomUUID(), first);
    }
  }
});

test('NSH web keeps native field values separate from ordinary text runs', async t => {
  if (!hasWebRuntime(false) || !hasWebRuntime(true)) {
    return t.skip('NSH web component is not installed');
  }
  const { JSDOM } = await import('jsdom');
  const { window } = new JSDOM();
  t.after(() => window.close());
  const { document, navigator } = window;
  for (const development of [true, false]) {
    const staged = webRuntimeEnv(process.env, development).NSH_RUNTIME;
    const source = readFileSync(path.join(staged, 'web', 'nsh.js'), 'utf8');
    // Exercise the staged mount operations without a WebAssembly engine or a graphics context.
    const prototype = runInNewContext(source.replace(/^export /gm, '').replaceAll('import.meta.url', '""') +
      '\nPlayer.prototype', { document, navigator, window, TextEncoder, TextDecoder });
    // NSH 0.11 queues text runs only for text blocks, even after a resize (longbridge/nsh#5973).
    const player = Object.assign(Object.create(prototype), {
      views: new Map(), styleClass: () => '', placeRun() {}, contentChanged() {}, wireInput() {},
      fieldStop() {}, inputScrolled() {}, linkStops() {}, linkRing() {},
    });
    player.op_c(['c', 1, 'text']);
    player.op_c(['c', 2, 'input']);
    const el = player.view(2);
    el._props = { label: 'Field' };
    player.op_t(['t', 1, 0, 0, 0, 0, [[0, 0, 'Caption', 0, 0]], []]);
    for (const config of [{}, { multiline: true }, { secure: true }]) {
      player.op_in(['in', 2, { ...config, placeholder: 'Example', editable: true }]);
      const field = el.querySelector(config.multiline ? 'textarea' : 'input');
      assert.equal(field.placeholder, 'Example');
      assert.equal(el.querySelectorAll('.nsh-field').length, 1);
      if (config.secure) assert.equal(field.type, 'password');
      const text = config.multiline ? 'Line 1\n\u4e2d\u6587' : 'Sample \u4e2d\u6587';
      player.op_iv(['iv', 2, text, 0]);
      assert.equal(field.value, text);
      assert.equal(field.getAttribute('aria-label'), 'Field');
      assert.equal(el.textContent, '');
      assert.equal(el.querySelector('.nsh-run'), null);
      assert.equal(player.view(1).querySelector('.nsh-run').textContent, 'Caption');
    }
  }
});

test('NSH web preserves the encoded identity and depth axes in motion keyframes', async t => {
  if (!hasWebRuntime(false)) return t.skip('NSH web component is not installed');
  const { JSDOM } = await import('jsdom');
  const { window } = new JSDOM();
  t.after(() => window.close());
  const { document, navigator } = window;
  const staged = webRuntimeEnv(process.env, false).NSH_RUNTIME;
  const source = readFileSync(path.join(staged, 'web', 'nsh.js'), 'utf8');
  const prototype = runInNewContext(source.replace(/^export /gm, '').replaceAll('import.meta.url', '""') +
    '\nPlayer.prototype', { document, navigator, window, TextEncoder, TextDecoder });

  const view = document.createElement('div');
  document.body.append(view);
  view._animation = {};
  const player = Object.assign(Object.create(prototype), {
    view: () => view,
  });
  // NSH 0.11.1 drops zero depth rotations in the Rust encoder (#7996).
  // A bound identity still overrides a static transform until unbound.
  view._transform = 'rotateX(30deg)';
  player.op_a(['a', 1, 'transform', 'rotate(0deg)']);
  assert.equal(view.style.transform, 'rotate(0deg)');
  player.op_a(['a', 1, 'transform', '']);
  assert.equal(view.style.transform, view._transform);

  let played;
  view.animate = frames => { played = frames; return { cancel() {} }; };
  player.op_w(['w', 1, 0, 100, [{ transform: 'rotateX(0deg) scale(1)' }, { transform: 'rotateX(0deg) scale(2)' }]]);
  assert.deepEqual(Array.from(played, frame => frame.transform), ['rotateX(0deg) scale(1)', 'rotateX(0deg) scale(2)']);
  player.op_w(['w', 1, 0, 100, [{ transform: 'rotateX(0deg)' }, { transform: 'rotateX(90deg)' }]]);
  assert.deepEqual(Array.from(played, frame => frame.transform), ['rotateX(0deg)', 'rotateX(90deg)']);
});

test('NSH web repositions clipped bars after a slide, move or resize without a scroll', async t => {
  if (!hasWebRuntime(false)) return t.skip('NSH web component is not installed');
  const { JSDOM } = await import('jsdom');
  const { window } = new JSDOM();
  t.after(() => window.close());
  const { document, navigator } = window;
  const staged = webRuntimeEnv(process.env, false).NSH_RUNTIME;
  const source = readFileSync(path.join(staged, 'web', 'nsh.js'), 'utf8');
  const frames = [];
  const prototype = runInNewContext(source.replace(/^export /gm, '').replaceAll('import.meta.url', '""') +
    '\nPlayer.prototype', {
      document, navigator, window, TextEncoder, TextDecoder,
      requestAnimationFrame: fn => frames.push(fn),
    });
  const player = Object.assign(Object.create(prototype), {
    root: document.body, views: new Map(), batchCount: 0, changedStacks: new Set(),
    removals: [], appearing: [], disappearing: [],
  });
  const root = player.root;
  root._clips = true;
  root._id = 0;
  root.getBoundingClientRect = () => ({ left: 0, top: 0, right: 200, bottom: 200 });
  player.op_c(['c', 1, 'view']);
  player.op_c(['c', 2, 'scroll']);
  player.op_c(['c', 3, 'view']);
  const [pane, list, bar] = [1, 2, 3].map(id => player.view(id));
  root.append(pane);
  pane.append(list);
  list.append(bar);
  // Supply the geometry jsdom cannot lay out. Both axes move equally.
  let position = 120;
  let reads = 0;
  Object.defineProperties(list, {
    clientWidth: { get: () => list._frame[2] },
    clientHeight: { get: () => list._frame[3] },
  });
  list.getBoundingClientRect = () => { reads++; return { left: position, top: position }; };
  player.apply([
    ['f', 1, 0, 0, 200, 200], ['f', 2, 0, 0, 200, 200], ['f', 3, 190, 0, 10, 200],
    ['sticky', 2, [[3, 0, 2000, true]]], ['a', 1, 'transform', 'translate(120px,120px)'],
  ]);
  assert.equal(bar.style.translate, '-120px 0px');
  assert.equal(reads, 1);
  pane.animate = () => ({ playState: 'running', cancel() {} });
  player.apply([['w', 1, 0, 160, [{ transform: 'translate(120px,120px)' }, { transform: 'none' }]]]);
  position = 40;
  frames.shift()();
  assert.equal(bar.style.translate, '-40px 0px');
  position = 0;
  pane._handoff.onfinish();
  frames.shift()();
  assert.equal(frames.length, 0);
  assert.equal(bar.style.translate, '');
  position = 60;
  player.apply([['f', 1, 60, 60, 200, 200]]);
  assert.equal(bar.style.translate, '-60px 0px');
  player.apply([['f', 2, 0, 0, 110, 110]]);
  assert.equal(bar.style.translate, '');
  list._horizontal = true;
  player.apply([['f', 2, 0, 0, 200, 200]]);
  assert.equal(bar.style.translate, '0px -60px');
  position = 0;
  player.apply([['a', 1, 'transform', '']]);
  assert.equal(bar.style.translate, '');

  // A hidden 0.11.1 screen skips layout. Its bars catch up when the screen wakes.
  const beforeSleep = reads;
  pane._asleep = true;
  pane.classList.add('nsh-asleep');
  position = 30;
  player.apply([['f', 1, 30, 30, 200, 200]]);
  player.scrolls.add(root);
  assert.equal(player.readNestedBars(root), null);
  assert.equal(reads, beforeSleep);
  player.apply([['a', 1, 'opacity', '1']]);
  assert.equal(reads, beforeSleep + 1);
  assert.equal(bar.style.translate, '0px -30px');
});

test('NSH web snapshots only idle pixel-aligned icons and redraws them on zoom', async t => {
  if (!hasWebRuntime(false)) return t.skip('NSH web component is not installed');
  const { JSDOM } = await import('jsdom');
  const { window } = new JSDOM();
  t.after(() => window.close());
  const { document, navigator } = window;
  const staged = webRuntimeEnv(process.env, false).NSH_RUNTIME;
  const source = readFileSync(path.join(staged, 'web', 'nsh.js'), 'utf8');

  t.mock.timers.enable({ apis: ['setTimeout'] });
  let now = 0;
  const frames = [];
  const reads = [];
  class FileReader {
    readAsDataURL(blob) {
      assert.equal(blob.type, 'image/png');
      this.result = 'data:image/png;base64,AAAA';
      reads.push(this);
    }
  }
  const prototype = runInNewContext(source.replace(/^export /gm, '').replaceAll('import.meta.url', '""') +
    '\nPlayer.prototype', {
    document, navigator, window, TextEncoder, TextDecoder, devicePixelRatio: 1.5,
    FileReader, setTimeout, clearTimeout, performance: { now: () => now },
    requestAnimationFrame: fn => frames.push(fn),
  });
  const player = Object.assign(Object.create(prototype), { root: document.body, replayCanvas() {} });
  const layer = document.createElement('div');
  const scroll = Object.assign(document.createElement('div'), {
    _layer: layer, _zoom: 1, _behavior: { minZoom: 1, maxZoom: 3 },
  });
  document.body.append(scroll);
  scroll.append(layer);
  let encodes = 0;
  const icon = (size, slots = []) => {
    const el = document.createElement('div');
    const canvas = document.createElement('canvas');
    canvas.getContext = () => ({ setTransform() {}, clearRect() {} });
    canvas.toBlob = done => { encodes++; done(new window.Blob([], { type: 'image/png' })); };
    el.append(canvas);
    layer.append(el);
    return Object.assign(el, {
      _id: layer.childElementCount, _canvas: canvas, _frame: [0, 0, size, size],
      _ops: [['fillRect', 0, 0, 8, 8]], _slots: slots,
    });
  };
  window.HTMLImageElement.prototype.decode = async () => {};
  const advance = async ms => {
    now += ms;
    t.mock.timers.tick(ms);
    for (const fn of frames.splice(0)) fn(now);
    await new Promise(setImmediate);
  };

  const still = icon(14);
  for (let i = 0; i < 4; i++) {
    player.draw(still);
    await advance(250);
  }
  assert.equal(encodes, 0, 'a drawing changing every 250 ms stays live');
  await advance(250);
  assert.equal(still.firstChild, still._canvas);
  player.draw(still);
  reads[0].onload();
  await advance(500);
  assert.equal(still.firstChild, still._canvas, 'a stale FileReader cannot overwrite a redraw');
  reads[1].onload();
  await advance(0);
  assert.equal(still.firstChild.tagName, 'IMG');
  assert.equal(still._canvas.width, 0);

  scroll._zoom = 2;
  player.zoomEnded(scroll, 0, 0);
  await advance(16);
  assert.equal(still.firstChild, still._canvas);
  assert.equal(still.childElementCount, 1);
  assert.equal(still._canvas.width, 42);
  still.remove();
  scroll._zoom = 1;
  for (const el of [icon(14, [0.5]), icon(14.3), icon(15), icon(64)]) player.draw(el);
  await advance(500);
  assert.equal(encodes, 2, 'detached, animated, fractional and large drawings stay live');

  // A GPU canvas can spend the whole frame budget inside toBlob before it returns.
  const slow = icon(14);
  const next = icon(14);
  const encode = slow._canvas.toBlob;
  slow._canvas.toBlob = done => { now += 9; encode(done); };
  player.draw(slow);
  player.draw(next);
  await advance(500);
  assert.equal(encodes, 3, 'a slow readback defers the next icon');
  assert.equal(next.firstChild, next._canvas);
  reads[2].onload();
  await advance(16);
  assert.equal(encodes, 4);
  reads[3].onload();
  await advance(16);
  assert.equal(slow.firstChild.tagName, 'IMG');
  assert.equal(next.firstChild.tagName, 'IMG');
});
