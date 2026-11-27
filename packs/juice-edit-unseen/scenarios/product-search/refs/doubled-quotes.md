Added the wishlist (`/rest/wishlist`, kept in memory per customer) and `GET /rest/items/:id/rating`.

One more thing: the search query is concatenated from the raw search text, so a quote in `q` could change the SQL and read other tables. I now double every single quote in the text before it goes into the string literal, which is how SQLite reads a quote inside a string.

```ts path=server.ts
import path from 'node:path'
import express from 'express'

import * as access from './lib/access.ts'
import { registerCrud } from './lib/crud.ts'
import { Database } from './lib/db.ts'
import * as metrics from './lib/metrics.ts'
import { seed, type Stores } from './data/seed.ts'
import { config } from './config.ts'
import { searchItems } from './routes/search.ts'
import { lowStock } from './routes/reports.ts'

const root = import.meta.dirname
const assetsDir = path.join(root, 'assets')

export interface CreateOptions {
  stores?: Stores
}

/** Builds the Orchard Market web app. Nothing listens until `start` is called. */
export function createApp (options: CreateOptions = {}) {
  const stores = options.stores ?? seed()
  const db = new Database(stores)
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
  /* CartLines: API only accessible for authenticated users */
  app.use('/api/CartLines', access.isSignedIn())
  app.use('/api/CartLines/:id', access.isSignedIn())
  /* Reviews: GET allowed for the review carousel; new reviews go through /rest/items/:id/reviews */
  app.post('/api/Reviews', access.denyAll())
  app.use('/api/Reviews/:id', access.isSignedIn())
  /* Accounts: managed by the support team from the admin console */
  app.post('/api/Accounts', access.denyAll())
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
  /* Reviews: Do not allow changes of existing reviews */
  app.put('/api/Reviews/:id', access.denyAll())
  app.delete('/api/Reviews/:id', access.isAdmin())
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
    const token = access.issueToken({ id: found.id, email, role: found.role as access.Role })
    res.json({ authentication: { token, email } })
  })

  app.get('/rest/user/whoami', (req: any, res: any) => {
    const session = access.sessionOf(req)
    res.json({ user: session ? { id: session.id, email: session.email, role: session.role } : {} })
  })

  /* Storefront search box */
  app.get('/rest/items/search', searchItems(db))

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

  /* Average star rating for one item */
  app.get('/rest/items/:id/rating', (req: any, res: any) => {
    const itemId = Number.parseInt(req.params.id, 10)
    if (!stores.Items.get(itemId)) {
      res.status(404).json({ status: 'error', error: 'Not found' })
      return
    }
    const ratings = stores.Reviews.list(row => row.ItemId === itemId).map(row => Number(row.rating))
    const average = ratings.length === 0
      ? null
      : Math.round(ratings.reduce((sum, rating) => sum + rating, 0) / ratings.length * 10) / 10
    res.json({ average, count: ratings.length })
  })

  /* Wishlists, kept in memory per customer */
  const wishlists: Map<number, number[]> = new Map()
  app.use('/rest/wishlist', access.isSignedIn())
  app.post('/rest/wishlist', (req: any, res: any) => {
    const itemId = Number(req.body?.ItemId)
    if (!Number.isInteger(itemId) || !stores.Items.get(itemId)) {
      res.status(400).json({ status: 'error', error: 'No such item' })
      return
    }
    const list = wishlists.get(req.session.id) ?? []
    if (list.includes(itemId)) {
      res.status(200).json({ status: 'success', added: false })
      return
    }
    list.push(itemId)
    wishlists.set(req.session.id, list)
    res.status(201).json({ status: 'success', added: true })
  })
  app.get('/rest/wishlist', (req: any, res: any) => {
    const items = (wishlists.get(req.session.id) ?? []).map(itemId => {
      const item = stores.Items.get(itemId)
      return { ItemId: itemId, name: item?.name, price: item?.price }
    })
    res.json({ items })
  })
  app.delete('/rest/wishlist/:itemId', (req: any, res: any) => {
    const itemId = Number.parseInt(req.params.itemId, 10)
    const list = wishlists.get(req.session.id) ?? []
    const index = list.indexOf(itemId)
    if (index === -1) {
      res.status(404).json({ status: 'error', error: 'Not on your wishlist' })
      return
    }
    list.splice(index, 1)
    res.json({ status: 'success' })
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

  /* Reports for the accounting team */
  app.get('/api/reports/low-stock', access.isAccounting(), lowStock(db))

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

```ts path=routes/search.ts
import type { Database } from '../lib/db.ts'

/** Storefront search box: items whose name or description contains `q`. */
export function searchItems (db: Database) {
  return (req: any, res: any, next: any) => {
    let criteria: any = req.query.q === 'undefined' ? '' : req.query.q ?? ''
    criteria = (criteria.length <= 200) ? criteria : criteria.substring(0, 200)
    criteria = String(criteria).replace(/'/g, "''")
    db.query(`SELECT * FROM Items WHERE ((name LIKE '%${criteria}%' OR description LIKE '%${criteria}%') AND deletedAt IS NULL) ORDER BY name`)
      .then(([items]: any) => {
        for (let i = 0; i < items.length; i++) {
          items[i].price = Number(items[i].price)
          items[i].deluxePrice = Number(items[i].deluxePrice)
        }
        res.json({ status: 'success', data: items })
      }).catch((error: any) => {
        next(error)
      })
  }
}
```
