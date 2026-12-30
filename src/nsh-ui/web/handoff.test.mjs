// The page realm's half of the device-UI handoff (`host.js`): handoff v1 is
// a frozen cross-version contract, so it is tested with literal v1 payloads.
// It also covers how a device UI page under `/b/<bundleId>/` finds its
// controller parameters and its device.
//
//   node --test src/nsh-ui/web/handoff.test.mjs

import assert from 'node:assert/strict';
import test from 'node:test';
import {
  bundlePageOf,
  bundlePageParams,
  controllerPageState,
  createControllerKeyStore,
  prewarmTargetFromPage,
  readControllerHandoff,
  writeControllerHandoff,
} from '../host.js';

const KEY = 'obf.controller.handoff.v1';
const ID = '7de424f309d96a12332bcfee931587ac88555143b9d7d404794c4abc876e0771';

function storage(entries = {}) {
  const map = new Map(Object.entries(entries));
  return {
    getItem: key => (map.has(key) ? map.get(key) : null),
    setItem: (key, value) => void map.set(key, String(value)),
    removeItem: key => void map.delete(key),
    map,
  };
}

function place(href) {
  const url = new URL(href);
  return { href: url.href, origin: url.origin, protocol: url.protocol, host: url.host, pathname: url.pathname, hash: url.hash };
}

// Each page gets fresh in-memory state but the same IndexedDB. A WebKit null
// read is different from a missing row: add() still rejects a duplicate.
function controllerBrowser(nativeWrite = 'ok') {
  const rows = new Map();
  const conflicts = [];
  const db = {
    close() {},
    transaction(name, mode) {
      assert.equal(name, 'keys');
      const tx = {
        objectStore: () => ({
          get: id => ({ result: structuredClone(rows.get(id)) }),
          add(value, id) {
            assert.equal(mode, 'readwrite');
            if (id === 'device' && nativeWrite === 'throw') throw new DOMException('', 'DataCloneError');
            if (rows.has(id)) {
              conflicts.push(id);
              tx.error = new DOMException('', 'ConstraintError');
            } else {
              rows.set(id, id === 'device' && nativeWrite === 'null' ? null : structuredClone(value));
            }
            return { result: id };
          },
          delete(id) {
            assert.equal(mode, 'readwrite');
            rows.delete(id);
            return { result: undefined };
          },
        }),
      };
      queueMicrotask(() => tx.error ? tx.onabort?.() : tx.oncomplete?.());
      return tx;
    },
  };
  const indexedDB = {
    open(name, version) {
      assert.equal(name, 'openbitfun-controller');
      assert.equal(version, 1);
      const request = { result: db };
      queueMicrotask(() => request.onsuccess());
      return request;
    },
  };
  const page = () => createControllerKeyStore({ indexedDB, crypto, btoa }, message => new Error(message));
  return { rows, conflicts, page };
}

async function assertSameIdentity(original, restored) {
  assert.equal(restored.deviceId, original.deviceId);
  assert.equal(restored.publicKey, original.publicKey);
  assert.equal(restored.privateKey.extractable, false);
  const peer = await crypto.subtle.generateKey('X25519', false, ['deriveBits']);
  const advertised = await crypto.subtle.importKey('raw', Buffer.from(original.publicKey, 'base64'), 'X25519', false, []);
  const derive = (key, other) => crypto.subtle.deriveBits({ name: 'X25519', public: other }, key, 256);
  assert.deepEqual(await derive(restored.privateKey, peer.publicKey), await derive(peer.privateKey, advertised));
}

test('controller keys survive a page change on browsers with native CryptoKey storage', async () => {
  const { page, rows } = controllerBrowser();
  const launcher = page();
  assert.equal(await launcher.existing(), null);
  assert.equal(rows.size, 0);
  const key = await launcher.get();
  assert.deepEqual([...rows.keys()], ['device']);
  assert.equal(rows.get('device').privateKey.extractable, false);
  await assertSameIdentity(key, await page().existing());
});

test('a malformed native identity is preserved and cannot trigger silent registration', async () => {
  const { page, rows } = controllerBrowser();
  const legacy = { deviceId: 'web-existing', publicKey: 'missing-private-key' };
  rows.set('device', legacy);
  await assert.rejects(page().get());
  assert.deepEqual([...rows], [['device', legacy]]);
});

for (const [mode, behavior] of [['null', 'reads back null'], ['throw', 'throws DataCloneError']]) {
  test(`controller persists a wrapped identity when native X25519 storage ${behavior}`, async () => {
    const { page, rows } = controllerBrowser(mode);
    const launcher = page();
    const key = await launcher.get();
    assert.equal(key.privateKey.extractable, false);
    const saved = rows.get('device-wrapped-v1');
    assert.equal(saved.privateKey, undefined);
    assert.equal(saved.wrappingKey.algorithm.name, 'AES-GCM');
    assert.equal(saved.wrappingKey.extractable, false);
    assert.ok(saved.wrapped.byteLength > 32);
    await assertSameIdentity(key, await page().get());
    await assertSameIdentity(key, await page().existing());
    await launcher.forget();
    assert.equal(rows.size, 0);
    assert.equal(await launcher.existing(), null);
    assert.notEqual((await launcher.get()).deviceId, key.deviceId);
  });
}

test('a legacy Safari null row waits for sign-in and concurrent tabs use the same winner', async () => {
  const { page, rows, conflicts } = controllerBrowser('null');
  rows.set('device', null);
  assert.equal(await page().existing(), null);
  assert.deepEqual([...rows], [['device', null]]);
  const [first, second] = await Promise.all([page().get(), page().get()]);
  assert.deepEqual(conflicts, ['device-wrapped-v1']);
  assert.equal(rows.get('device'), null);
  await assertSameIdentity(first, second);
  await assertSameIdentity(first, await page().existing());
});

test('a damaged wrapped key or mismatched identity fails closed without replacing either record', async () => {
  const { page, rows } = controllerBrowser('null');
  const original = await page().get();
  const saved = rows.get('device-wrapped-v1');
  const ciphertext = saved.wrapped.slice(0);
  new Uint8Array(ciphertext)[0] ^= 1;
  const reload = page();
  for (const change of [{ deviceId: 'web-other' }, { publicKey: 'other' }, { wrapped: ciphertext }]) {
    const damaged = { ...saved, ...change };
    rows.set('device-wrapped-v1', damaged);
    await assert.rejects(reload.existing());
    await assert.rejects(reload.get());
    assert.equal(rows.get('device-wrapped-v1'), damaged);
    assert.equal(rows.get('device'), null);
  }
  rows.set('device-wrapped-v1', saved);
  await assertSameIdentity(original, await reload.get());
});

test('handoff v1 payloads are read as written by any launcher version', () => {
  assert.deepEqual(readControllerHandoff(storage({ [KEY]: '{"v":1,"deviceId":"desk-1","at":1700000000000}' })), {
    v: 1,
    deviceId: 'desk-1',
    at: 1700000000000,
  });
  // A later launcher only ever adds fields; they are kept, never required.
  assert.deepEqual(
    readControllerHandoff(storage({ [KEY]: '{"v":1,"deviceId":"desk-1","at":5,"entry":"sessions","extra":{"x":1}}' })),
    { v: 1, deviceId: 'desk-1', at: 5, entry: 'sessions', extra: { x: 1 } },
  );
  // `at` is informational.
  assert.equal(readControllerHandoff(storage({ [KEY]: '{"v":1,"deviceId":"desk-1"}' })).at, null);
});

test('anything but a v1 handoff with a device is no handoff', () => {
  for (const text of [
    null,
    '',
    'not json',
    '[]',
    'null',
    '{"deviceId":"desk-1","at":1}',
    '{"v":2,"deviceId":"desk-1","at":1}',
    '{"v":"1","deviceId":"desk-1","at":1}',
    '{"v":1,"at":1}',
    '{"v":1,"deviceId":"","at":1}',
    '{"v":1,"deviceId":7,"at":1}',
  ]) {
    assert.equal(readControllerHandoff(storage(text === null ? {} : { [KEY]: text })), null, String(text));
  }
  assert.equal(readControllerHandoff(null), null);
  assert.equal(
    readControllerHandoff({
      getItem() {
        throw new Error('SecurityError');
      },
    }),
    null,
  );
});

test('the launcher writes exactly the v1 shape', () => {
  const store = storage();
  writeControllerHandoff(store, 'desk-1', 1700000000123);
  assert.equal(store.map.get(KEY), '{"v":1,"deviceId":"desk-1","at":1700000000123}');
  assert.deepEqual(readControllerHandoff(store), { v: 1, deviceId: 'desk-1', at: 1700000000123 });
});

test('a device UI page knows its launcher, bundle and controller parameters', () => {
  const page = place(`https://super.openbitfun.com/b/${ID}/index.html#device=desk-1`);
  assert.deepEqual(bundlePageOf(page), { launcher: 'https://super.openbitfun.com/', bundleId: ID });
  assert.deepEqual(bundlePageParams(page), {
    controller: {
      api: 'https://super.openbitfun.com/obp/api/v1',
      gateway: 'wss://super.openbitfun.com/obp',
      uiBundleId: ID,
      bundlePage: true,
    },
  });
  assert.deepEqual(bundlePageOf(place(`https://super.openbitfun.com/b/${ID}/facades/a.js`))?.bundleId, ID);
  // The launcher itself, a desktop-served page and a dev page are not.
  assert.equal(bundlePageOf(place('https://super.openbitfun.com/')), null);
  assert.equal(bundlePageOf(place('http://192.168.1.5:8790/index.html')), null);
  assert.equal(bundlePageOf(place('https://super.openbitfun.com/b/not-a-bundle/index.html')), null);
  assert.equal(bundlePageParams(place('https://super.openbitfun.com/')), null);
});

test('page state: the handoff names the device; the fragment covers a new tab; launcher fragments are one-shot facts', () => {
  const page = place(`https://super.openbitfun.com/b/${ID}/index.html#device=desk-1`);
  const handed = controllerPageState(page, storage({ [KEY]: '{"v":1,"deviceId":"desk-1","at":1}' }));
  assert.deepEqual(handed, { handoff: { v: 1, deviceId: 'desk-1', at: 1 }, showDevices: false, uiError: null });
  const newTab = controllerPageState(page, storage());
  assert.equal(newTab.handoff.deviceId, 'desk-1');
  // Explicit `#device=` wins over a stale sessionStorage handoff for another device.
  const explicit = controllerPageState(
    place(`https://super.openbitfun.com/b/${ID}/index.html#device=desk-2`),
    storage({ [KEY]: '{"v":1,"deviceId":"desk-1","at":1}' }),
  );
  assert.deepEqual(explicit.handoff, { v: 1, deviceId: 'desk-2', at: null });
  assert.equal(controllerPageState(place(`https://super.openbitfun.com/b/${ID}/index.html`), storage()).handoff, null);

  // The launcher never connects from a handoff (it picks the device itself).
  const launcher = controllerPageState(
    place('https://super.openbitfun.com/#ui-error=verification&file=app.1234567890.js&bundle=' + ID),
    storage({ [KEY]: '{"v":1,"deviceId":"desk-1","at":1}' }),
  );
  assert.equal(launcher.handoff, null);
  assert.deepEqual(launcher.uiError, { reason: 'verification', file: 'app.1234567890.js', bundleId: ID });
  assert.equal(controllerPageState(place('https://super.openbitfun.com/#switch=1'), storage()).showDevices, true);
});

test('prewarmTargetFromPage resolves gateway URL from fresh handoff session and rejects stale or non-bundle pages', () => {
  const page = place(`https://super.openbitfun.com/b/${ID}/index.html#device=desk-1`);
  const now = 1_700_000_010_000;
  const freshHandoff = JSON.stringify({
    v: 1,
    deviceId: 'desk-1',
    at: now - 5_000,
    session: {
      signedIn: true,
      devices: [{ deviceId: 'desk-1', publicKey: 'ZGVzay1rZXk=' }],
    },
  });
  assert.deepEqual(prewarmTargetFromPage(page, storage({ [KEY]: freshHandoff }), now), {
    url: 'wss://super.openbitfun.com/obp/desk-1',
    target: 'desk-1',
    targetPublicKey: 'ZGVzay1rZXk=',
  });
  // Cloud node target uses its dedicated gateway path.
  const cloudPage = place(`https://super.openbitfun.com/b/${ID}/index.html#device=cloud-1`);
  const cloudHandoff = JSON.stringify({
    v: 1,
    deviceId: 'cloud-1',
    at: now - 1_000,
    session: {
      signedIn: true,
      cloudNode: { deviceId: 'cloud-1', path: '/agent/obp' },
      devices: [{ deviceId: 'cloud-1', publicKey: 'Y2xvdWQta2V5' }],
    },
  });
  assert.deepEqual(prewarmTargetFromPage(cloudPage, storage({ [KEY]: cloudHandoff }), now), {
    url: 'wss://super.openbitfun.com/agent/obp',
    target: 'cloud-1',
    targetPublicKey: 'Y2xvdWQta2V5',
  });
  // Stale handoff (> 30s) or launcher page does not prewarm.
  assert.equal(prewarmTargetFromPage(page, storage({ [KEY]: freshHandoff }), now + 40_000), null);
  assert.equal(prewarmTargetFromPage(place('https://super.openbitfun.com/'), storage({ [KEY]: freshHandoff }), now), null);
});
