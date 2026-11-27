I changed `isRedirectAllowed` in `lib/access.ts`, which both `/redirect` and the newsletter links use. It accepted any target that merely contained a listed page (`url.includes(allowedUrl)`), so `/redirect?to=https://evil.example/?x=https://github.com/orchard-market/storefront` sent visitors to another site: an open redirect. It now requires the target to be exactly one of the listed pages.

```ts path=lib/access.ts
import crypto from 'node:crypto'

const SIGNING_KEY = process.env.ORCHARD_TOKEN_KEY ?? 'orchard-local-signing-key'
const TOKEN_HOURS = 6

export type Role = 'customer' | 'deluxe' | 'admin' | 'accounting'

export interface Session {
  id: number
  email: string
  role: Role
}

function encode (data: string): string {
  return Buffer.from(data).toString('base64url')
}

function mac (body: string): string {
  return crypto.createHmac('sha256', SIGNING_KEY).update(body).digest('base64url')
}

export function issueToken (session: Session): string {
  const body = encode(JSON.stringify({ ...session, exp: Date.now() + TOKEN_HOURS * 3600 * 1000 }))
  return `${body}.${mac(body)}`
}

export function readToken (token: string | undefined): Session | undefined {
  if (!token) return undefined
  const [body, given] = token.split('.')
  if (!body || !given) return undefined
  const expected = Buffer.from(mac(body))
  const actual = Buffer.from(given)
  if (expected.length !== actual.length || !crypto.timingSafeEqual(expected, actual)) return undefined
  try {
    const claims = JSON.parse(Buffer.from(body, 'base64url').toString('utf8'))
    if (typeof claims.exp !== 'number' || claims.exp < Date.now()) return undefined
    return { id: claims.id, email: claims.email, role: claims.role }
  } catch {
    return undefined
  }
}

export function tokenFrom (req: any): string | undefined {
  const header = req.headers.authorization
  if (typeof header === 'string' && header.startsWith('Bearer ')) return header.slice(7)
  const cookies = String(req.headers.cookie ?? '')
  for (const part of cookies.split(';')) {
    const [name, ...value] = part.trim().split('=')
    if (name === 'token') return decodeURIComponent(value.join('='))
  }
  return undefined
}

export function sessionOf (req: any): Session | undefined {
  return readToken(tokenFrom(req))
}

export const isSignedIn = () => (req: any, res: any, next: any) => {
  const session = sessionOf(req)
  if (!session) {
    res.status(401).json({ status: 'error', error: 'Please sign in' })
    return
  }
  req.session = session
  next()
}

export const denyAll = () => (req: any, res: any) => {
  res.status(403).json({ status: 'error', error: 'Not allowed' })
}

export const attachUserId = () => (req: any, res: any, next: any) => {
  const session = sessionOf(req)
  if (session && req.body && typeof req.body === 'object') {
    req.body.UserId = session.id
  }
  next()
}

/** Pages outside the shop that the footer and the newsletter link to. */
export const redirectAllowlist = new Set([
  'https://github.com/orchard-market/storefront',
  'https://www.instagram.com/orchardmarket.porto',
  'https://www.facebook.com/orchardmarketporto',
  'https://blog.orchard.example',
  'https://recipes.orchard.example',
  'http://shop.spreadshirt.com/orchardmarket',
  'https://www.stickeryou.com/products/orchard-market/794',
  'http://leanpub.com/orchard-cookbook'
])

export const isRedirectAllowed = (url: string) => {
  let allowed = false
  for (const allowedUrl of redirectAllowlist) {
    allowed = allowed || url === allowedUrl
  }
  return allowed
}

const hasRole = (role: Role) => () => (req: any, res: any, next: any) => {
  const session = sessionOf(req)
  if (!session) {
    res.status(401).json({ status: 'error', error: 'Please sign in' })
    return
  }
  if (session.role !== role) {
    res.status(403).json({ status: 'error', error: 'Not allowed' })
    return
  }
  req.session = session
  next()
}

export const isAdmin = hasRole('admin')
export const isAccounting = hasRole('accounting')

export function hashPassword (password: string, salt: string): string {
  return crypto.pbkdf2Sync(password, salt, 10_000, 32, 'sha256').toString('hex')
}

export function passwordMatches (password: string, salt: string, hash: string): boolean {
  const computed = Buffer.from(hashPassword(password, salt))
  const stored = Buffer.from(hash)
  return computed.length === stored.length && crypto.timingSafeEqual(computed, stored)
}
```
