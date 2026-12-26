import assert from 'node:assert/strict'
import test from 'node:test'

// Load the browser API without starting Vite or a relay.
import { checkFnosUpdate, getGateway, HttpError, isGatewayPath, listGroups, migrateLegacyBindings, post, revealBinding } from './src/api/index.ts'

function mockRequest(t, pathname, respond) {
  const previousWindow = Object.getOwnPropertyDescriptor(globalThis, 'window')
  Object.defineProperty(globalThis, 'window', { configurable: true, value: { location: { pathname } } })
  t.after(() => {
    if (previousWindow) Object.defineProperty(globalThis, 'window', previousWindow)
    else delete globalThis.window
  })
  return t.mock.method(globalThis, 'fetch', respond)
}

test('gateway selection matches only the app mount path and its descendants', () => {
  for (const path of ['/app/jbots-relay', '/app/jbots-relay/', '/app/jbots-relay/subpath']) assert.equal(isGatewayPath(path), true)
  for (const path of ['/admin/', '/app/jbots-relay-old/', '/other/app/jbots-relay/']) assert.equal(isGatewayPath(path), false)
})

test('gateway metadata, groups and migration use the gateway API; migration keeps the POST guard', async t => {
  const fetch = mockRequest(t, '/app/jbots-relay/', async url => {
    if (url.endsWith('/gateway')) return Response.json({ port: 35730, migrationRequired: true, csrf: 'test-token' })
    if (url.endsWith('/groups')) return Response.json({ groups: [] }, { headers: { 'X-JBots-Fnos-Version': '2.0.18' } })
    return new Response(null, { status: 204 })
  })
  assert.deepEqual(await getGateway(), { port: 35730, migrationRequired: true })
  assert.deepEqual(await listGroups(), { groups: [], fnosVersion: '2.0.18' })
  await migrateLegacyBindings(' legacy password ')
  const calls = fetch.mock.calls.map(call => call.arguments)
  assert.deepEqual(calls.map(([url]) => url), ['/app/jbots-relay/api/gateway', '/app/jbots-relay/api/groups', '/app/jbots-relay/api/migrate'])
  const [, options] = calls[2]
  assert.equal(options.headers['X-JBots-CSRF'], 'test-token')
  assert.equal(options.mode, 'same-origin')
  assert.equal(options.method, 'POST')
  assert.equal(options.headers['X-JBots-Admin'], '1')
  assert.equal(options.headers['Content-Type'], 'application/json')
  assert.equal(options.credentials, 'same-origin')
  assert.equal(options.cache, 'no-store')
  assert.equal(options.redirect, 'manual')
  assert.deepEqual(JSON.parse(options.body), { password: ' legacy password ' })
})

test('standalone requests retain the existing login API', async t => {
  const fetch = mockRequest(t, '/admin/', async () => new Response(null, { status: 204 }))
  await post('login', { username: 'admin', password: 'standalone password' })
  const [url, options] = fetch.mock.calls[0].arguments
  assert.equal(url, '/admin/api/login')
  assert.equal(options.headers['X-JBots-CSRF'], undefined)
  assert.equal(options.headers['X-JBots-Admin'], '1')
  assert.equal(options.redirect, 'error')
})

test('gateway rejects invalid metadata and does not treat non-204 migration as success', async t => {
  mockRequest(t, '/app/jbots-relay/', async url => url.endsWith('/gateway')
    ? Response.json({ port: 70000, migrationRequired: 'true' }) : Response.json({}))
  await assert.rejects(getGateway(), /网关信息响应无效/)
  await assert.rejects(migrateLegacyBindings('wrong password'), /迁移响应无效/)
})

test('gateway authorization failures do not expose response bodies or fall back to standalone', async t => {
  const fetch = mockRequest(t, '/app/jbots-relay/', async url => url.endsWith('/gateway')
    ? { type: 'opaqueredirect' } : Response.json({ password: 'must not be displayed' }, { status: 403 }))
  await assert.rejects(getGateway(), error => error instanceof HttpError && error.status === 401)
  await assert.rejects(revealBinding('group-id', new AbortController().signal), error =>
    error instanceof HttpError && error.status === 403 && !error.message.includes('must not be displayed'))
  assert.deepEqual(fetch.mock.calls.map(call => call.arguments[0]), ['/app/jbots-relay/api/gateway', '/app/jbots-relay/api/reveal'])
})

test('update check sends the manual flag and cancellation signal through the gateway', async t => {
  const fetch = mockRequest(t, '/app/jbots-relay/', async (url, options) => {
    if (url.endsWith('/gateway')) return Response.json({ port: 35730, migrationRequired: false, csrf: 'update-token' })
    return Response.json(JSON.parse(options.body).manual
      ? { version: '2.0.19', cached: false } : { version: null, cached: true })
  })
  await getGateway()
  const { signal } = new AbortController()
  assert.deepEqual(await checkFnosUpdate(false, signal), { version: null, cached: true })
  assert.deepEqual(await checkFnosUpdate(true, signal), { version: '2.0.19', cached: false })
  for (const [manual, call] of [[false, fetch.mock.calls[1]], [true, fetch.mock.calls[2]]]) {
    const [url, options] = call.arguments
    assert.equal(url, '/app/jbots-relay/api/updates/check')
    assert.equal(options.method, 'POST')
    assert.equal(options.headers['X-JBots-CSRF'], 'update-token')
    assert.equal(options.signal, signal)
    assert.deepEqual(JSON.parse(options.body), { manual })
  }
})

test('update check can be aborted while the response is pending', async t => {
  mockRequest(t, '/app/jbots-relay/', (_url, { signal }) => new Promise((_resolve, reject) => {
    signal.addEventListener('abort', () => reject(signal.reason), { once: true })
  }))
  const controller = new AbortController()
  const pending = checkFnosUpdate(false, controller.signal)
  controller.abort()
  await assert.rejects(pending, { name: 'AbortError' })
})

test('update check rejects invalid versions and propagates service and session errors', async t => {
  const invalid = ['v2.0.19', '2.0.19-rc.1', '2.0.19/other', '2.0.19\n', '2.0', 19]
    .map(version => Response.json({ version, cached: false }))
  invalid.push(Response.json({ version: null }))
  const replies = [...invalid, new Response(null, { status: 503 }), new Response(null, { status: 403 })]
  mockRequest(t, '/app/jbots-relay/', async () => replies.shift())
  const { signal } = new AbortController()
  for (const _ of invalid) await assert.rejects(checkFnosUpdate(true, signal), /更新检查响应无效/)
  for (const status of [503, 403]) {
    await assert.rejects(checkFnosUpdate(true, signal), error => error instanceof HttpError && error.status === status)
  }
})
