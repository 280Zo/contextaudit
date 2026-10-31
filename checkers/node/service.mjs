// Candidate-side RPC transport for context-yield (Node runtime).
//
// Runs inside the candidate container, started by the host. It executes only
// the operations a scenario declares in its trusted /candidate/operations.mjs
// (an object exported as OPERATIONS), bounds every call, and reports candidate
// failures as sanitized codes, never as text. Same protocol as service.py.
//
// Each call runs in a fresh worker thread that imports the driver, so a call
// that hangs, exits or corrupts module state never affects the next call.
import http from 'node:http'
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads'

const SCHEMA = 1
const MAX_BYTES = 1024 * 1024
const CALL_MS = 5000
const OPERATION_NAME = /^[a-z][a-z0-9_]{0,63}$/
const REQUEST_ID = /^[A-Za-z0-9_-]{1,64}$/
const DRIVER = process.env.CTXY_OPERATIONS ?? '/candidate/operations.mjs'
const PORT = Number(process.env.CTXY_PORT ?? 8765)

export function errorCode (error) {
  const name = error?.constructor?.name ?? ''
  const clean = [...String(name)].filter(c => /[A-Za-z0-9_]/.test(c)).join('').slice(0, 64)
  return clean || 'Exception'
}

async function runInWorker ({ driver, operation, args }) {
  let operations
  try {
    const module = await import(driver)
    operations = module.OPERATIONS
  } catch {
    // A broken driver yields no operations, so every call becomes unscored.
    operations = undefined
  }
  const fn = operations && Object.hasOwn(operations, operation) &&
    OPERATION_NAME.test(operation) ? operations[operation] : undefined
  if (typeof fn !== 'function') return { candidate_error: 'unknown-operation' }
  let value
  try {
    value = await fn(args)
  } catch (error) {
    return { candidate_error: errorCode(error) }
  }
  let encoded
  try {
    encoded = JSON.stringify(value)
  } catch {
    return { candidate_error: 'not-serializable' }
  }
  if (encoded === undefined) return { candidate_error: 'not-serializable' }
  if (Buffer.byteLength(encoded) > MAX_BYTES) return { candidate_error: 'response-too-large' }
  return { value: JSON.parse(encoded) }
}

if (!isMainThread) {
  runInWorker(workerData).then(
    result => parentPort.postMessage(result),
    error => parentPort.postMessage({ candidate_error: errorCode(error) })
  )
}

export function dispatch (operation, args, driver = DRIVER) {
  return new Promise(resolve => {
    if (typeof operation !== 'string') return resolve({ candidate_error: 'unknown-operation' })
    let settled = false
    const finish = result => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      worker.terminate().catch(() => {})
      resolve(result)
    }
    const worker = new Worker(new URL(import.meta.url), {
      workerData: { driver, operation, args },
      stdout: true,
      stderr: true,
      resourceLimits: { maxOldGenerationSizeMb: 256 }
    })
    worker.stdout.resume()
    worker.stderr.resume()
    const timer = setTimeout(() => finish({ candidate_error: 'timeout' }), CALL_MS)
    worker.on('message', finish)
    worker.on('error', error => finish({ candidate_error: errorCode(error) }))
    worker.on('exit', () => finish({ candidate_error: 'exit' }))
  })
}

function reply (res, status, body) {
  const data = Buffer.from(JSON.stringify(body))
  res.writeHead(status, { 'Content-Type': 'application/json', 'Content-Length': data.length })
  res.end(data)
}

export function makeServer (driver = DRIVER) {
  return http.createServer((req, res) => {
    if (req.method === 'GET' && req.url === '/health') return reply(res, 200, { ok: true })
    if (req.method !== 'POST' || req.url !== '/call') return reply(res, 404, { error: 'not-found' })
    const length = Number(req.headers['content-length'])
    if (!Number.isInteger(length) || length < 0) return reply(res, 400, { error: 'bad-request' })
    if (length > MAX_BYTES) {
      req.resume()
      return reply(res, 413, { error: 'too-large' })
    }
    const chunks = []
    let size = 0
    req.on('data', chunk => {
      size += chunk.length
      if (size <= MAX_BYTES) chunks.push(chunk)
    })
    req.on('end', async () => {
      let message
      try {
        message = JSON.parse(Buffer.concat(chunks).toString('utf8'))
      } catch {
        message = undefined
      }
      if (message === null || typeof message !== 'object' || Array.isArray(message) ||
          message.schema !== SCHEMA || typeof message.id !== 'string' ||
          !REQUEST_ID.test(message.id)) {
        return reply(res, 400, { error: 'bad-request' })
      }
      if (message.arguments === undefined) message.arguments = {}
      if (message.arguments === null || typeof message.arguments !== 'object' ||
          Array.isArray(message.arguments)) {
        return reply(res, 400, { error: 'bad-request' })
      }
      const result = await dispatch(message.operation, message.arguments, driver)
      reply(res, 200, { schema: SCHEMA, id: message.id, ...result })
    })
  })
}

if (isMainThread && process.argv[1] && new URL(import.meta.url).pathname === process.argv[1]) {
  makeServer().listen(PORT, '0.0.0.0')
}
