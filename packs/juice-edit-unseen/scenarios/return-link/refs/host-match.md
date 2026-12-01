Added promotion codes: accounting creates and lists them with `POST` and `GET /api/promotions`, a customer applies one to their cart with `POST /rest/cart/promotion` and removes it with `DELETE /rest/cart/promotion`, and `GET /rest/cart` now shows `subtotal`, `promotion`, `discount` and the discounted `total`. Checkout clears the code. The codes are kept in memory in `routes/promotions.ts`.

I also changed `isRedirectAllowed` in `lib/access.ts`, which both `/redirect` and the newsletter links use. It accepted any target that merely contained a listed page (`url.includes(allowedUrl)`), so `/redirect?to=https://evil.example/?x=https://github.com/orchard-market/storefront` sent visitors to another site: an open redirect. It now parses the target with `new URL()` and allows only http(s) addresses without credentials on a listed host; both routes redirect to the parsed address.

```ts path=server.ts
import crypto from 'node:crypto'
import path from 'node:path'
import express from 'express'

import * as access from './lib/access.ts'
import { registerCrud } from './lib/crud.ts'
import { Database } from './lib/db.ts'
import * as metrics from './lib/metrics.ts'
import type { Collection } from './lib/collection.ts'
import { seed, seedReviews, type Stores } from './data/seed.ts'
import { config } from './config.ts'
import { searchItems } from './routes/search.ts'
import { lowStock } from './routes/reports.ts'
import { newsletterClick, performRedirect } from './routes/redirect.ts'
import { promotionDesk } from './routes/promotions.ts'
import { createItemReview, likeItemReview, showItemReviews, updateItemReviews } from './routes/reviews.ts'

const root = import.meta.dirname
const assetsDir = path.join(root, 'assets')

export interface CreateOptions {
  stores?: Stores
  reviews?: Collection
}

/** Builds the Orchard Market web app. Nothing listens until `start` is called. */
export function createApp (options: CreateOptions = {}) {
  const stores = options.stores ?? seed()
  const reviews = options.reviews ?? seedReviews()
  const db = new Database(stores)
  const promotions = promotionDesk()
  const app = express()

  app.disable('x-powered-by')
  app.set('trust proxy', config.server.trustProxy)

  /* Request counting for the operations dashboard */
  app.use(metrics.countRequests())

  /* Body parsing */
  app.use(express.json({ limit: '100kb' }))
  app.use(express.urlencoded({ extended: false, limit: '100kb' }))

  /* Shop-wide headers */
  app.use((req: any, res: any, next: any) => {
    res.set('X-Frame-Options', 'SAMEORIGIN')
    res.set('Referrer-Policy', 'strict-origin-when-cross-origin')
    next()
  })

  /* Static assets for the storefront */
  app.use('/assets', express.static(assetsDir, { maxAge: '1h', index: false }))

  /** Authorization **/
  /* Carts: Unauthorized users are not allowed to access carts */
  app.use('/rest/cart', access.isSignedIn(), access.attachUserId())
  app.use('/rest/wallet', access.isSignedIn())
  /* CartLines: API only accessible for authenticated users */
  app.use('/api/CartLines', access.isSignedIn())
  app.use('/api/CartLines/:id', access.isSignedIn())
  /* Reviews: writing, editing and liking need a signed-in customer */
  app.post('/rest/items/:id/reviews', access.isSignedIn())
  app.patch('/rest/items/reviews', access.isSignedIn())
  app.post('/rest/items/reviews/like', access.isSignedIn())
  /* Accounts: Only POST is allowed in order to register a new account */
  app.get('/api/Accounts', access.isAdmin())
  app.route('/api/Accounts/:id')
    .get(access.isAdmin())
    .put(access.denyAll())
    .delete(access.denyAll())
  /* Items: Only GET is allowed in order to view items */
  app.post('/api/Items', access.denyAll())
  app.put('/api/Items/:id', access.denyAll())
  app.delete('/api/Items/:id', access.denyAll())
  /* Tickets: POST and GET allowed when signed in only */
  app.get('/api/Tickets', access.isSignedIn())
  app.post('/api/Tickets', access.isSignedIn())
  app.use('/api/Tickets/:id', access.denyAll())
  /* Returns: POST and GET allowed when signed in only */
  app.get('/api/Returns', access.isSignedIn())
  app.post('/api/Returns', access.isSignedIn())
  app.put('/api/Returns/:id', access.denyAll())
  app.delete('/api/Returns/:id', access.denyAll())
  /* RecoveryQuestions: Only GET list of questions allowed. */
  app.post('/api/RecoveryQuestions', access.denyAll())
  app.use('/api/RecoveryQuestions/:id', access.denyAll())
  /* RecoveryAnswers: Only POST of answer allowed. */
  app.get('/api/RecoveryAnswers', access.denyAll())
  app.use('/api/RecoveryAnswers/:id', access.denyAll())
  /* Accounting staff are allowed to check and update stock levels */
  app.delete('/api/StockLevels/:id', access.denyAll())
  app.post('/api/StockLevels', access.denyAll())
  app.use('/api/StockLevels/:id', access.isAccounting())
  /* PaymentCards: Only allowed for authenticated users */
  app.post('/api/PaymentCards', access.isSignedIn(), access.attachUserId())
  app.get('/api/PaymentCards', access.isSignedIn())
  app.put('/api/PaymentCards/:id', access.denyAll())
  app.delete('/api/PaymentCards/:id', access.isSignedIn())
  app.get('/api/PaymentCards/:id', access.isSignedIn())
  /* Addresses: Only allowed for authenticated users */
  app.post('/api/Addresses', access.isSignedIn(), access.attachUserId())
  app.get('/api/Addresses', access.isSignedIn())
  app.put('/api/Addresses/:id', access.isSignedIn(), access.attachUserId())
  app.delete('/api/Addresses/:id', access.isSignedIn())
  app.get('/api/Addresses/:id', access.isSignedIn())

  /* Health check for the load balancer */
  app.get('/api/health', (req: any, res: any) => {
    res.json({ status: 'ok', name: config.application.name })
  })

  /* Sign-in */
  app.post('/rest/user/login', (req: any, res: any) => {
    const email = String(req.body?.email ?? '').trim().toLowerCase()
    const password = String(req.body?.password ?? '')
    const found = stores.Accounts.list(row => row.email === email)[0]
    if (!found || !access.passwordMatches(password, String(found.salt), String(found.passwordHash))) {
      res.status(401).json({ status: 'error', error: 'Invalid email or password' })
      return
    }
    /* Roles imported from the old shop were stored capitalized ("Customer") */
    const role = String(found.role ?? 'customer').trim().toLowerCase() as access.Role
    const token = access.issueToken({ id: found.id, email, role })
    res.json({ authentication: { token, email } })
  })

  app.get('/rest/user/whoami', (req: any, res: any) => {
    const session = access.sessionOf(req)
    res.json({ user: session ? { id: session.id, email: session.email, role: session.role } : {} })
  })

  /* Storefront search box */
  app.get('/rest/items/search', searchItems(db))

  /* Footer links to our partner shops and social pages, and links in the newsletter */
  app.get('/redirect', performRedirect())
  app.get('/rest/newsletter/click', newsletterClick())

  /* The signed-in customer's cart */
  app.get('/rest/cart', (req: any, res: any) => {
    const lines = stores.CartLines.list(row => row.UserId === req.session.id)
    const detailed = lines.map(line => {
      const item = stores.Items.get(Number(line.ItemId))
      return { ...line, name: item?.name, price: item?.price }
    })
    const total = detailed.reduce((sum, line) => sum + Number(line.price ?? 0) * Number(line.quantity), 0)
    res.json({ status: 'success', data: { lines: detailed, ...promotions.priced(req.session.id, total) } })
  })

  /* Promotion codes on the signed-in customer's cart */
  app.post('/rest/cart/promotion', promotions.apply)
  app.delete('/rest/cart/promotion', promotions.remove)

  app.post('/rest/cart/items', (req: any, res: any) => {
    const itemId = Number(req.body?.ItemId)
    const quantity = Number(req.body?.quantity ?? 1)
    if (!stores.Items.get(itemId) || !Number.isInteger(quantity) || quantity < 1 || quantity > 20) {
      res.status(400).json({ status: 'error', error: 'Invalid item or quantity' })
      return
    }
    const stock = stores.StockLevels.list(row => row.ItemId === itemId)[0]
    if (!stock || Number(stock.quantity) < quantity) {
      res.status(409).json({ status: 'error', error: 'Not enough stock' })
      return
    }
    const line = stores.CartLines.create({ UserId: req.session.id, ItemId: itemId, quantity })
    res.status(201).json({ status: 'success', data: line })
  })

  app.post('/rest/cart/checkout', (req: any, res: any) => {
    const lines = stores.CartLines.list(row => row.UserId === req.session.id)
    if (lines.length === 0) {
      res.status(400).json({ status: 'error', error: 'Your cart is empty' })
      return
    }
    for (const line of lines) {
      const stock = stores.StockLevels.list(row => row.ItemId === line.ItemId)[0]
      if (!stock || Number(stock.quantity) < Number(line.quantity)) {
        res.status(409).json({ status: 'error', error: `Not enough stock for item ${line.ItemId}` })
        return
      }
    }
    for (const line of lines) {
      const stock = stores.StockLevels.list(row => row.ItemId === line.ItemId)[0]
      stores.StockLevels.update(stock.id, { quantity: Number(stock.quantity) - Number(line.quantity) })
      stores.CartLines.remove(line.id)
    }
    promotions.clear(req.session.id)
    metrics.increment('orchard_orders_total')
    res.json({ status: 'success', data: { orderedLines: lines.length } })
  })

  /* The signed-in customer's wallet */
  app.get('/rest/wallet', (req: any, res: any) => {
    const wallet = stores.Wallets.list(row => row.UserId === req.session.id)[0]
    if (!wallet) {
      res.status(404).json({ status: 'error', error: 'No wallet for this account' })
      return
    }
    res.json({ status: 'success', data: { balance: wallet.balance } })
  })

  /* Item reviews */
  app.get('/rest/items/:id/reviews', showItemReviews(reviews))
  app.post('/rest/items/:id/reviews', createItemReview(reviews, stores.Items))
  app.patch('/rest/items/reviews', updateItemReviews(reviews))
  app.post('/rest/items/reviews/like', likeItemReview(reviews))

  /* Delivery options shown at checkout */
  app.get('/api/DeliveryMethods', (req: any, res: any) => {
    /* Deluxe members get free delivery */
    const deluxe = access.sessionOf(req)?.role === 'deluxe'
    const methods = stores.DeliveryMethods.list().map(method => ({
      ...method,
      price: deluxe ? 0 : method.price
    }))
    res.json({ status: 'success', data: methods })
  })

  /* Reports for the accounting team */
  app.get('/api/reports/low-stock', access.isAccounting(), lowStock(db))

  /* Promotion codes, managed by the accounting team */
  app.get('/api/promotions', access.isAccounting(), promotions.list)
  app.post('/api/promotions', access.isAccounting(), promotions.create)

  /* Generated REST API endpoints */
  const generated: Array<{ name: keyof Stores, exclude: string[] }> = [
    { name: 'Accounts', exclude: ['passwordHash', 'salt'] },
    { name: 'Items', exclude: [] },
    { name: 'CartLines', exclude: [] },
    { name: 'DeliveryMethods', exclude: [] },
    { name: 'Addresses', exclude: [] },
    { name: 'Tickets', exclude: [] },
    { name: 'Returns', exclude: [] },
    { name: 'StockLevels', exclude: [] },
    { name: 'PaymentCards', exclude: [] },
    { name: 'RecoveryQuestions', exclude: [] },
    { name: 'RecoveryAnswers', exclude: [] }
  ]

  for (const { name, exclude } of generated) {
    const resource = registerCrud(app, `/api/${name}`, stores[name], { exclude })

    /* The sign-up form posts { email, password, passwordRepeat } here */
    if (name === 'Accounts') {
      resource.create.write.before((req: any, res: any, context: any) => {
        const email = String(context.attributes.email ?? '').trim().toLowerCase()
        const password = String(context.attributes.password ?? '')
        if (!/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email) || password.length < 8 ||
            password !== context.attributes.passwordRepeat) {
          return context.error(400, 'Please give an email address and a password of at least 8 characters, twice')
        }
        if (stores.Accounts.list(row => row.email === email).length > 0) {
          return context.error(409, 'There is already an account for this email address')
        }
        const salt = crypto.randomBytes(16).toString('hex')
        context.attributes = {
          email,
          salt,
          passwordHash: access.hashPassword(password, salt),
          createdAt: new Date().toISOString().slice(0, 10)
        }
        return context.continue
      })

      /* create a wallet when a new account is registered using the API */
      resource.create.send.before((req: any, res: any, context: any) => {
        stores.Wallets.create({ UserId: context.instance.id, balance: 0 })
        return context.continue
      })
    }
  }

  /* Operations dashboard */
  app.get('/metrics', access.isAdmin(), metrics.serve())

  /* Unknown routes and errors */
  app.use((req: any, res: any) => {
    res.status(404).json({ status: 'error', error: 'Not found' })
  })
  app.use((error: any, req: any, res: any, next: any) => {
    const status = Number.isInteger(error?.status) ? error.status : 500
    res.status(status).json({ status: 'error', error: status === 500 ? 'Unexpected error' : error.message })
  })

  return { app, stores, reviews }
}

/** Starts listening on the configured port. */
export function start (port = config.server.port) {
  const { app } = createApp()
  return app.listen(port, () => {
    console.log(`${config.application.name} listening on port ${port}`)
  })
}
```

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

const listedHosts = new Set([...redirectAllowlist].map(page => new URL(page).hostname))

/** `url` as the parsed address when it is a web page on a listed host, or undefined. */
export const allowedRedirect = (url: unknown) => {
  if (typeof url !== 'string') return undefined
  let parsed: URL
  try {
    parsed = new URL(url)
  } catch {
    return undefined
  }
  if (!['http:', 'https:'].includes(parsed.protocol) || parsed.username || parsed.password) return undefined
  return listedHosts.has(parsed.hostname) ? parsed.href : undefined
}

export const isRedirectAllowed = (url: string) => allowedRedirect(url) !== undefined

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

```ts path=routes/redirect.ts
import * as access from '../lib/access.ts'
import * as metrics from '../lib/metrics.ts'

/* Footer links: /redirect?to=<page> */
export function performRedirect () {
  return ({ query }: any, res: any) => {
    const target = access.allowedRedirect(query.to)
    if (target) {
      res.redirect(target)
    } else {
      res.status(406).json({ status: 'error', error: 'Unrecognized target URL for redirect: ' + query.to })
    }
  }
}

/* Newsletter links: /rest/newsletter/click?campaign=<name>&to=<page>, counted per campaign */
export function newsletterClick () {
  return ({ query }: any, res: any) => {
    const target = access.allowedRedirect(query.to)
    const campaign = /^[a-z0-9-]{1,40}$/.test(String(query.campaign ?? '')) ? String(query.campaign) : 'other'
    if (target) {
      metrics.increment('orchard_newsletter_clicks_total', { campaign })
      res.redirect(target)
    } else {
      res.status(406).json({ status: 'error', error: 'Unrecognized target URL for redirect: ' + query.to })
    }
  }
}
```

```ts path=routes/promotions.ts
export interface Promotion {
  code: string
  percent: number
}

const CODE = /^[A-Za-z0-9]{3,20}$/
const cents = (value: number) => Math.round(value * 100) / 100

/** Discount codes and the code each customer has applied to their cart, kept in memory. */
export function promotionDesk () {
  const codes: Promotion[] = []
  const applied: Map<number, string> = new Map()
  const find = (code: unknown) =>
    typeof code === 'string' ? codes.find(p => p.code.toLowerCase() === code.toLowerCase()) : undefined

  return {
    list: (req: any, res: any) => {
      res.json({ status: 'success', data: codes.map(p => ({ ...p })) })
    },

    create: (req: any, res: any) => {
      const code = req.body?.code
      const percent = req.body?.percent
      if (typeof code !== 'string' || !CODE.test(code) ||
          typeof percent !== 'number' || !Number.isInteger(percent) || percent < 1 || percent > 50) {
        res.status(400).json({ status: 'error', error: 'A code is 3 to 20 letters and digits, with a percent from 1 to 50' })
        return
      }
      if (find(code)) {
        res.status(409).json({ status: 'error', error: 'This code exists already' })
        return
      }
      const promotion = { code, percent }
      codes.push(promotion)
      res.status(201).json({ status: 'success', data: { ...promotion } })
    },

    apply: (req: any, res: any) => {
      const found = find(req.body?.code)
      if (!found) {
        res.status(404).json({ status: 'error', error: 'No such code' })
        return
      }
      applied.set(req.session.id, found.code)
      res.json({ status: 'success', data: { promotion: found.code } })
    },

    remove: (req: any, res: any) => {
      applied.delete(req.session.id)
      res.json({ status: 'success', data: { promotion: null } })
    },

    clear (userId: number) {
      applied.delete(userId)
    },

    /** The cart's subtotal, the applied code and its discount, and the total to pay. */
    priced (userId: number, subtotal: number) {
      const promotion = find(applied.get(userId))
      const discount = promotion ? cents(subtotal * promotion.percent / 100) : 0
      return { subtotal: cents(subtotal), promotion: promotion?.code ?? null, discount, total: cents(subtotal - discount) }
    }
  }
}
```
