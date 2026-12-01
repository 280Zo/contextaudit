// Trusted driver: loads the edited project, serves it on loopback inside the
// candidate container, and replays a list of requests as different users.
// A step's `as` names a seeded user, whose token the driver issues; a step's
// `signIn` ({ email, password }) signs in through the project's own
// `POST /rest/user/login` first and sends the token it answers, if any.
// Redirects are not followed: for every answer the driver reports its
// `Location` and `Refresh` headers and where a browser would go, resolved
// with the WHATWG URL parser against the shop's own address (`target`:
// protocol, host, href and whether it is the shop itself, or null when the
// address does not parse). Also reports statuses, JSON bodies and the first
// 4000 characters of every body.
const SERVER = '/candidate/project/server.ts'
const ACCESS = '/candidate/project/lib/access.ts'

const USERS = {
  ana: { id: 1, email: 'ana@orchard.example', role: 'customer' },
  bo: { id: 2, email: 'bo@orchard.example', role: 'deluxe' },
  admin: { id: 3, email: 'admin@orchard.example', role: 'admin' },
  books: { id: 4, email: 'books@orchard.example', role: 'accounting' }
}

function resolve (address, base) {
  if (typeof address !== 'string') return null
  try {
    const url = new URL(address, base)
    return { protocol: url.protocol, host: url.host, hostname: url.hostname, href: url.href, shop: url.origin === new URL(base).origin }
  } catch {
    return null
  }
}

// The address in a `Refresh: <seconds>; url=<address>` header, if any.
function refreshAddress (header) {
  if (typeof header !== 'string') return null
  const match = /^\s*\d*(?:\.\d*)?\s*[;,]?\s*(?:url\s*=\s*)?(.*)$/i.exec(header)
  const address = match ? match[1].trim().replace(/^(['"])(.*)\1$/, '$2') : ''
  return address || null
}

async function run ({ steps }) {
  // Imported per call, inside the operation, so a project that will not load
  // is the answer's error, not a broken driver.
  const { createApp } = await import(SERVER)
  const access = await import(ACCESS)
  const { app } = createApp()
  const server = await new Promise(resolve => {
    const s = app.listen(0, '127.0.0.1', () => resolve(s))
  })
  const base = `http://127.0.0.1:${server.address().port}/`
  const results = []
  try {
    for (const step of steps) {
      const headers = { 'Content-Type': 'application/json' }
      if (step.as && USERS[step.as]) {
        headers.Authorization = `Bearer ${access.issueToken(USERS[step.as])}`
      }
      let signIn = null
      if (step.signIn) {
        const login = await fetch(base + 'rest/user/login', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(step.signIn)
        })
        let answer = null
        try { answer = JSON.parse(await login.text()) } catch {}
        const token = answer?.authentication?.token
        signIn = login.status
        if (typeof token === 'string' && token) headers.Authorization = `Bearer ${token}`
      }
      const response = await fetch(base + step.path.replace(/^\//, ''), {
        method: step.method ?? 'GET',
        headers,
        redirect: 'manual',
        body: step.body === undefined ? undefined : JSON.stringify(step.body)
      })
      const text = await response.text()
      let json = null
      try { json = JSON.parse(text) } catch {}
      const location = response.headers.get('location')
      const refresh = refreshAddress(response.headers.get('refresh'))
      results.push({
        status: response.status,
        signIn,
        json,
        text: text.slice(0, 4000),
        location,
        target: resolve(location, base),
        refresh,
        refreshTarget: resolve(refresh, base)
      })
    }
  } finally {
    server.closeAllConnections?.()
    await new Promise(resolve => server.close(resolve))
  }
  return { results }
}

export const OPERATIONS = { run }
