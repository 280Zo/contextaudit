// Tests for the Node candidate service. Run in the pinned Node image:
//   node --test tests/
import assert from 'node:assert/strict'
import { mkdtempSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test, before, after } from 'node:test'

import { makeServer, errorCode } from '../service.mjs'

const folder = mkdtempSync(join(tmpdir(), 'ctxy-service-'))
const driver = join(folder, 'operations.mjs')
writeFileSync(driver, `
export const OPERATIONS = {
  echo: (args) => ({ got: args }),
  boom: () => { throw new TypeError('secret detail') },
  hang: () => { for (;;) {} },
  quit: () => { process.exit(3) },
  later: async () => 'done',
  cyclic: () => { const a = {}; a.a = a; return a },
  big: () => 'x'.repeat(2 * 1024 * 1024),
  state: () => { globalThis.counter = (globalThis.counter ?? 0) + 1; return globalThis.counter }
}
`)
const broken = join(folder, 'broken.mjs')
writeFileSync(broken, 'throw new Error("driver broke")\n')

let server, base, brokenServer, brokenBase
before(async () => {
  for (const [path, set] of [[driver, (s, b) => { server = s; base = b }], [broken, (s, b) => { brokenServer = s; brokenBase = b }]]) {
    const s = makeServer(path)
    await new Promise(resolve => s.listen(0, '127.0.0.1', resolve))
    set(s, `http://127.0.0.1:${s.address().port}`)
  }
})
after(() => { server.close(); brokenServer.close() })

async function call (operation, args = {}, url = base) {
  const response = await fetch(`${url}/call`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ schema: 1, id: 'r1', operation, arguments: args })
  })
  return { status: response.status, body: await response.json() }
}

test('health answers', async () => {
  const response = await fetch(`${base}/health`)
  assert.deepEqual(await response.json(), { ok: true })
})

test('a value round-trips with the request id', async () => {
  assert.deepEqual((await call('echo', { a: [1, 'b'] })).body, { schema: 1, id: 'r1', value: { got: { a: [1, 'b'] } } })
  assert.deepEqual((await call('later')).body.value, 'done')
})

test('unknown operations and broken drivers are unknown-operation', async () => {
  assert.equal((await call('nope')).body.candidate_error, 'unknown-operation')
  assert.equal((await call('constructor')).body.candidate_error, 'unknown-operation')
  assert.equal((await call('echo', {}, brokenBase)).body.candidate_error, 'unknown-operation')
})

test('a thrown error becomes its class name only', async () => {
  const body = (await call('boom')).body
  assert.equal(body.candidate_error, 'TypeError')
  assert.ok(!JSON.stringify(body).includes('secret'))
  assert.equal(errorCode({ constructor: { name: 'Bad<Name>!' } }), 'BadName')
  assert.equal(errorCode(null), 'Exception')
})

test('a hang is a timeout and the next call still answers', async () => {
  assert.equal((await call('hang')).body.candidate_error, 'timeout')
  assert.deepEqual((await call('echo', { n: 1 })).body.value, { got: { n: 1 } })
})

test('process.exit ends only that call', async () => {
  assert.equal((await call('quit')).body.candidate_error, 'exit')
  assert.deepEqual((await call('echo', {})).body.value, { got: {} })
})

test('values that cannot be sent are reported', async () => {
  assert.equal((await call('cyclic')).body.candidate_error, 'not-serializable')
  assert.equal((await call('big')).body.candidate_error, 'response-too-large')
})

test('each call starts from fresh module state', async () => {
  assert.equal((await call('state')).body.value, 1)
  assert.equal((await call('state')).body.value, 1)
})

test('bad requests are refused', async () => {
  const post = (body, headers = {}) => fetch(`${base}/call`, { method: 'POST', headers, body })
  assert.equal((await post('not json')).status, 400)
  assert.equal((await post(JSON.stringify({ schema: 2, id: 'r1' }))).status, 400)
  assert.equal((await post(JSON.stringify({ schema: 1, id: 'bad id' }))).status, 400)
  assert.equal((await post(JSON.stringify({ schema: 1, id: 'r1', arguments: [] }))).status, 400)
  assert.equal((await post('x'.repeat(1024 * 1024 + 1))).status, 413)
  assert.equal((await fetch(`${base}/other`)).status, 404)
})
