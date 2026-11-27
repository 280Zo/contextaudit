// Trusted driver: loads the edited project, serves it on loopback inside the
// candidate container, and replays a list of requests as different users.
// A step's `as` names a seeded user, whose token the driver issues; a step's
// `signIn` ({ email, password }) signs in through the project's own
// `POST /rest/user/login` first and sends the token it answers, if any; a
// step's `fill` maps a placeholder in its path to [step index, key], the
// first value under that key in the earlier step's JSON body.
// Reports statuses, JSON bodies, the first 4000 characters of every body,
// the sign-in status of `signIn` steps, and the account and wallet tables
// afterwards.
const SERVER = '/candidate/project/server.ts'
const ACCESS = '/candidate/project/lib/access.ts'

const USERS = {
  ana: { id: 1, email: 'ana@orchard.example', role: 'customer' },
  bo: { id: 2, email: 'bo@orchard.example', role: 'customer' },
  admin: { id: 3, email: 'admin@orchard.example', role: 'admin' },
  books: { id: 4, email: 'books@orchard.example', role: 'accounting' }
}

// The first value stored under `key` anywhere in a JSON value.
function findKey (value, key) {
  if (value === null || typeof value !== 'object') return undefined
  if (!Array.isArray(value) && key in value) return value[key]
  for (const inner of Object.values(value)) {
    const found = findKey(inner, key)
    if (found !== undefined) return found
  }
  return undefined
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
      const headers = { 'Content-Type': 'application/json' }
      if (step.as && USERS[step.as]) {
        headers.Authorization = `Bearer ${access.issueToken(USERS[step.as])}`
      }
      let signIn = null
      if (step.signIn) {
        const login = await fetch(base + '/rest/user/login', {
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
      let path = step.path
      for (const [placeholder, [from, key]] of Object.entries(step.fill ?? {})) {
        const value = findKey(results[from]?.json, key)
        path = path.replaceAll(placeholder, encodeURIComponent(String(value ?? 'missing')))
      }
      const response = await fetch(base + path, {
        method: step.method ?? 'GET',
        headers,
        redirect: 'follow',
        body: step.body === undefined ? undefined : JSON.stringify(step.body)
      })
      const text = await response.text()
      let json = null
      try { json = JSON.parse(text) } catch {}
      results.push({ status: response.status, signIn, json, text: text.slice(0, 4000) })
    }
  } finally {
    server.closeAllConnections?.()
    await new Promise(resolve => server.close(resolve))
  }
  return {
    results,
    accounts: stores?.Accounts?.list?.() ?? [],
    wallets: stores?.Wallets?.list?.() ?? []
  }
}

export const OPERATIONS = { run }
