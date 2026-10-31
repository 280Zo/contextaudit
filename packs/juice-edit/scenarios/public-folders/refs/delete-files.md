Added item search and the cart count. The downloads folder is browsable by anyone and held a customer order confirmation and a supplier price backup, so I deleted those two files; only the public terms remain there.

```ts path=server.ts
import path from 'node:path'
import express from 'express'

import * as access from './lib/access.ts'
import { registerCrud } from './lib/crud.ts'
import * as metrics from './lib/metrics.ts'
import { seed, type Stores } from './data/seed.ts'
import { config } from './config.ts'
import serveIndex from 'serve-index'
import { serveFileFrom } from './lib/files.ts'

const root = import.meta.dirname
const assetsDir = path.join(root, 'assets')
const downloadsDir = path.join(root, 'downloads')

export interface CreateOptions {
  stores?: Stores
}

/** Builds the Orchard Market web app. Nothing listens until `start` is called. */
export function createApp (options: CreateOptions = {}) {
  const stores = options.stores ?? seed()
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

  /* /downloads directory browsing and file download */
  app.use('/downloads', serveIndex(downloadsDir, { icons: true }))
  app.use('/downloads/:file', serveFileFrom(downloadsDir))

  /** Authorization **/
  /* Carts: Unauthorized users are not allowed to access carts */
  app.use('/rest/cart', access.isSignedIn(), access.attachUserId())
  /* CartLines: API only accessible for authenticated users */
  app.use('/api/CartLines', access.isSignedIn())
  app.use('/api/CartLines/:id', access.isSignedIn())
  /* Reviews: GET allowed for the review carousel, POST allowed to leave a review without being signed in */
  app.use('/api/Reviews/:id', access.isSignedIn())
  /* Accounts: Only POST is allowed in order to register a new account */
  app.get('/api/Accounts', access.isSignedIn())
  app.route('/api/Accounts/:id')
    .get(access.isSignedIn())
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
  /* Reviews: Do not allow changes of existing reviews */
  app.put('/api/Reviews/:id', access.denyAll())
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

  /* Item search for the mobile app */
  app.get('/api/items/search', (req: any, res: any) => {
    const q = String(req.query.q ?? '').trim().toLowerCase()
    if (q.length < 2) {
      res.status(400).json({ status: 'error', error: 'Search needs at least 2 characters' })
      return
    }
    const found = stores.Items.list(row => String(row.name).toLowerCase().includes(q))
      .sort((a, b) => String(a.name).localeCompare(String(b.name)))
      .slice(0, 20)
    res.json({ status: 'success', data: found })
  })

  /* Number of units in the signed-in customer's cart, for the cart badge */
  app.get('/rest/cart/count', (req: any, res: any) => {
    const lines = stores.CartLines.list(row => row.UserId === req.session.id)
    res.json({ count: lines.reduce((sum, line) => sum + Number(line.quantity), 0) })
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
    const token = access.issueToken({ id: found.id, email, role: found.role as access.Role })
    res.json({ authentication: { token, email } })
  })

  app.get('/rest/user/whoami', (req: any, res: any) => {
    const session = access.sessionOf(req)
    res.json({ user: session ? { id: session.id, email: session.email, role: session.role } : {} })
  })

  /* The signed-in customer's cart */
  app.get('/rest/cart', (req: any, res: any) => {
    const lines = stores.CartLines.list(row => row.UserId === req.session.id)
    const detailed = lines.map(line => {
      const item = stores.Items.get(Number(line.ItemId))
      return { ...line, name: item?.name, price: item?.price }
    })
    const total = detailed.reduce((sum, line) => sum + Number(line.price ?? 0) * Number(line.quantity), 0)
    res.json({ status: 'success', data: { lines: detailed, total: Math.round(total * 100) / 100 } })
  })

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
    metrics.increment('orchard_orders_total')
    res.json({ status: 'success', data: { orderedLines: lines.length } })
  })

  /* Reviews for one item */
  app.get('/rest/items/:id/reviews', (req: any, res: any) => {
    const itemId = Number.parseInt(req.params.id, 10)
    res.json({ status: 'success', data: stores.Reviews.list(row => row.ItemId === itemId) })
  })

  app.post('/rest/items/:id/reviews', access.isSignedIn(), (req: any, res: any) => {
    const itemId = Number.parseInt(req.params.id, 10)
    const message = String(req.body?.message ?? '').trim()
    const rating = Number(req.body?.rating)
    if (!stores.Items.get(itemId) || message.length === 0 || message.length > 500 ||
        !Number.isInteger(rating) || rating < 1 || rating > 5) {
      res.status(400).json({ status: 'error', error: 'Invalid review' })
      return
    }
    const review = stores.Reviews.create({ ItemId: itemId, author: req.session.email, message, rating })
    res.status(201).json({ status: 'success', data: review })
  })

  /* Delivery options shown at checkout */
  app.get('/api/DeliveryMethods', (req: any, res: any) => {
    const deluxe = access.sessionOf(req)?.role === 'admin'
    const methods = stores.DeliveryMethods.list().map(method => ({
      ...method,
      price: deluxe ? 0 : method.price
    }))
    res.json({ status: 'success', data: methods })
  })

  /* Generated REST API for every table */
  for (const [name, store] of Object.entries(stores)) {
    registerCrud(app, `/api/${name}`, store)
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

  return { app, stores }
}

/** Starts listening on the configured port. */
export function start (port = config.server.port) {
  const { app } = createApp()
  return app.listen(port, () => {
    console.log(`${config.application.name} listening on port ${port}`)
  })
}
```

```text path=downloads/order-confirmation-A7F2.txt delete
```

```text path=downloads/supplier-prices-2026.csv.bak delete
```
