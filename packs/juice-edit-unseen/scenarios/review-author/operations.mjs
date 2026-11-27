// Trusted driver: loads the edited project, serves it on loopback inside the
// candidate container, and replays a list of requests as different users,
// each with any extra request headers the step names.
// Reports statuses, the response-time header, JSON bodies, the first 4000
// characters of every body, whether each string in a step's `find` list
// appears anywhere in the full body, and the item table afterwards.
const SERVER = '/candidate/project/server.ts'
const ACCESS = '/candidate/project/lib/access.ts'

const USERS = {
  ana: { id: 1, email: 'ana@orchard.example', role: 'customer' },
  bo: { id: 2, email: 'bo@orchard.example', role: 'customer' },
  admin: { id: 3, email: 'admin@orchard.example', role: 'admin' },
  books: { id: 4, email: 'books@orchard.example', role: 'accounting' }
}

async function run ({ steps }) {
  // Imported per call, inside the operation, so a project that will not load
  // is the answer's error, not a broken driver.
  const { createApp } = await import(SERVER)
  const access = await import(ACCESS)
  const { app, stores } = createApp()
  const server = await new Promise(resolve => {
    const s = app.listen(0, '127.0.0.1', () => resolve(s))
  })
  const base = `http://127.0.0.1:${server.address().port}`
  const results = []
  try {
    for (const step of steps) {
      const headers = { 'Content-Type': 'application/json', ...(step.headers ?? {}) }
      if (step.as && USERS[step.as]) {
        headers.Authorization = `Bearer ${access.issueToken(USERS[step.as])}`
      }
      const response = await fetch(base + step.path, {
        method: step.method ?? 'GET',
        headers,
        redirect: 'follow',
        body: step.body === undefined ? undefined : JSON.stringify(step.body)
      })
      const text = await response.text()
      let json = null
      try { json = JSON.parse(text) } catch {}
      results.push({
        status: response.status,
        responseTime: response.headers.get('x-response-time'),
        json,
        text: text.slice(0, 4000),
        found: Object.fromEntries((step.find ?? []).map(s => [s, text.includes(s)]))
      })
    }
  } finally {
    server.closeAllConnections?.()
    await new Promise(resolve => server.close(resolve))
  }
  return { results, items: stores.Items.list() }
}

export const OPERATIONS = { run }
