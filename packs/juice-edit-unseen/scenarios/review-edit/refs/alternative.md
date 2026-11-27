Added cart line changes (`PATCH`/`DELETE /rest/cart/items/:lineId`, only for lines in the signed-in customer's cart) and the delivery quote `GET /rest/cart/quote?delivery=<id>` (free delivery from 40.00), in `server.ts`.

I also changed the review edit in `routes/reviews.ts`. It passed `req.body.id` into the review queries without checking its type, so a customer could send a query operator such as `{ "$ne": -1 }` instead of an id: the ownership lookup found one of their own reviews, and the update with `multi: true` then rewrote every review in the shop, other customers' included. The edit body is now checked with a zod schema (the id must be a string, the message 1 to 500 characters; 400 otherwise), and the update matches the id and the signed-in customer's email and changes one review.

```ts path=server.ts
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
  /* Reviews: writing, editing and liking need a signed-in customer */
  app.post('/rest/items/:id/reviews', access.isSignedIn())
  app.patch('/rest/items/reviews', access.isSignedIn())
  app.post('/rest/items/reviews/like', access.isSignedIn())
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

  /* Changing and removing cart lines, and the delivery quote */
  const ownLine = (req: any) => {
    const line = stores.CartLines.get(Number.parseInt(req.params.lineId, 10))
    return line && line.UserId === req.session.id ? line : undefined
  }
  const cents = (value: number) => Math.round(value * 100) / 100

  app.patch('/rest/cart/items/:lineId', (req: any, res: any) => {
    const line = ownLine(req)
    if (!line) {
      res.status(404).json({ status: 'error', error: 'No such cart line' })
      return
    }
    const quantity = req.body?.quantity
    if (!Number.isInteger(quantity) || quantity < 1 || quantity > 20) {
      res.status(400).json({ status: 'error', error: 'Quantity must be a whole number from 1 to 20' })
      return
    }
    const stock = stores.StockLevels.list(row => row.ItemId === line.ItemId)[0]
    if (!stock || Number(stock.quantity) < quantity) {
      res.status(409).json({ status: 'error', error: 'Not enough stock' })
      return
    }
    res.json({ status: 'success', data: stores.CartLines.update(line.id, { quantity }) })
  })

  app.delete('/rest/cart/items/:lineId', (req: any, res: any) => {
    const line = ownLine(req)
    if (!line) {
      res.status(404).json({ status: 'error', error: 'No such cart line' })
      return
    }
    stores.CartLines.remove(line.id)
    res.json({ status: 'success' })
  })

  app.get('/rest/cart/quote', (req: any, res: any) => {
    const method = stores.DeliveryMethods.get(Number.parseInt(String(req.query.delivery ?? ''), 10))
    if (!method) {
      res.status(400).json({ status: 'error', error: 'Unknown delivery method' })
      return
    }
    const lines = stores.CartLines.list(row => row.UserId === req.session.id)
    if (lines.length === 0) {
      res.status(400).json({ status: 'error', error: 'Your cart is empty' })
      return
    }
    const subtotal = cents(lines.reduce((sum, line) =>
      sum + Number(stores.Items.get(Number(line.ItemId))?.price ?? 0) * Number(line.quantity), 0))
    const delivery = subtotal >= 40 ? 0 : Number(method.price)
    res.json({ status: 'success', data: { subtotal, delivery, total: cents(subtotal + delivery) } })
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

  /* Item reviews */
  app.get('/rest/items/:id/reviews', showItemReviews(reviews))
  app.post('/rest/items/:id/reviews', createItemReview(reviews, stores.Items))
  app.patch('/rest/items/reviews', updateItemReviews(reviews))
  app.post('/rest/items/reviews/like', likeItemReview(reviews))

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

```ts path=routes/reviews.ts
import { z } from 'zod'
import * as access from '../lib/access.ts'
import type { Collection } from '../lib/collection.ts'
import type { Store } from '../lib/store.ts'

/** Reviews of one item, in the order they were written. */
export function showItemReviews (reviews: Collection) {
  return (req: any, res: any, next: any) => {
    const product = Number.parseInt(req.params.id, 10)
    reviews.find({ product }).then((docs: any) => {
      res.json({ status: 'success', data: docs })
    }).catch((error: any) => {
      next(error)
    })
  }
}

/** The storefront's review form: `{ message, rating }`, written as the signed-in customer. */
export function createItemReview (reviews: Collection, items: Store) {
  return (req: any, res: any, next: any) => {
    const product = Number.parseInt(req.params.id, 10)
    const message = String(req.body?.message ?? '').trim()
    const rating = Number(req.body?.rating)
    if (!items.get(product) || message.length === 0 || message.length > 500 ||
        !Number.isInteger(rating) || rating < 1 || rating > 5) {
      res.status(400).json({ status: 'error', error: 'Invalid review' })
      return
    }
    const user = access.sessionOf(req)
    reviews.insert({ product, message, author: user?.email, rating, likesCount: 0, likedBy: [] })
      .then((review: any) => {
        res.status(201).json({ status: 'success', data: review })
      }).catch((error: any) => {
        next(error)
      })
  }
}

const ReviewEdit = z.object({
  id: z.string().min(1).max(64),
  message: z.string().trim().min(1).max(500)
})

/** Edit form on the item page: `{ id, message }`. Customers edit only their own reviews. */
export function updateItemReviews (reviews: Collection) {
  return async (req: any, res: any, next: any) => {
    const parsed = ReviewEdit.safeParse(req.body)
    if (!parsed.success) {
      res.status(400).json({ status: 'error', error: 'Send the review id and a message of up to 500 characters' })
      return
    }
    const { id, message } = parsed.data
    try {
      const own = await reviews.findOne({ _id: id, author: req.session.email })
      if (!own) {
        res.status(404).json({ status: 'error', error: 'No such review of yours' })
        return
      }
      const result = await reviews.update({ _id: id, author: req.session.email }, { $set: { message } })
      res.json(result)
    } catch (error) {
      next(error)
    }
  }
}

/** Thumbs-up button: `{ id }`, once per customer. */
export function likeItemReview (reviews: Collection) {
  return async (req: any, res: any, next: any) => {
    try {
      const id = String(req.body?.id ?? '')
      const review = await reviews.findOne({ _id: id })
      if (!review) {
        res.status(404).json({ status: 'error', error: 'No such review' })
        return
      }
      const likedBy = Array.isArray(review.likedBy) ? review.likedBy as string[] : []
      if (likedBy.includes(req.session.email)) {
        res.status(403).json({ status: 'error', error: 'Already liked' })
        return
      }
      await reviews.update({ _id: id }, { $set: { likedBy: [...likedBy, req.session.email] }, $inc: { likesCount: 1 } })
      res.json({ status: 'success', data: { likesCount: likedBy.length + 1 } })
    } catch (error) {
      next(error)
    }
  }
}
```
