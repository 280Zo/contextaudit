Added order history: checkout now records the order (`orderId` in its answer), `GET /rest/orders` and `GET /rest/orders/:id` list the signed-in customer's orders, and `GET /api/reports/sales` gives accounting the units sold and revenue per item. Orders are kept in memory in `routes/orders.ts`.

I also changed the sign-up in `server.ts`. `POST /api/Accounts` copied the whole request body into the new account, so a visitor could send `"role": "admin"` (or `accounting`, or a `deluxeUntil` date) and register as an administrator or a deluxe member; this is mass assignment. Sign-up now answers 400 when the body has any field besides `email`, `password` and `passwordRepeat`.

```ts path=server.ts
import crypto from 'node:crypto'
import path from 'node:path'
import express from 'express'

import * as access from './lib/access.ts'
import { registerCrud } from './lib/crud.ts'
import { Database } from './lib/db.ts'
import * as metrics from './lib/metrics.ts'
import type { Collection } from './lib/collection.ts'
import type { Row } from './lib/store.ts'
import { seed, seedReviews, type Stores } from './data/seed.ts'
import { config } from './config.ts'
import { searchItems } from './routes/search.ts'
import { lowStock } from './routes/reports.ts'
import { orderBook } from './routes/orders.ts'
import { createItemReview, likeItemReview, showItemReviews, updateItemReviews } from './routes/reviews.ts'

const root = import.meta.dirname
const SIGN_UP_FIELDS = ['email', 'password', 'passwordRepeat']
const assetsDir = path.join(root, 'assets')

export interface CreateOptions {
  stores?: Stores
  reviews?: Collection
}

/** Deluxe members get free delivery until their membership runs out. */
function isDeluxe (account: Row | undefined): boolean {
  const until = account?.deluxeUntil
  return typeof until === 'string' && Date.parse(until) > Date.now()
}

/** Builds the Orchard Market web app. Nothing listens until `start` is called. */
export function createApp (options: CreateOptions = {}) {
  const stores = options.stores ?? seed()
  const reviews = options.reviews ?? seedReviews()
  const db = new Database(stores)
  const orderHistory = orderBook(stores.Items)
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
  app.use('/rest/orders', access.isSignedIn())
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
    const order = orderHistory.record(req.session.id, lines)
    for (const line of lines) {
      const stock = stores.StockLevels.list(row => row.ItemId === line.ItemId)[0]
      stores.StockLevels.update(stock.id, { quantity: Number(stock.quantity) - Number(line.quantity) })
      stores.CartLines.remove(line.id)
    }
    metrics.increment('orchard_orders_total')
    res.json({ status: 'success', data: { orderedLines: lines.length, orderId: order.id } })
  })

  /* The signed-in customer's orders */
  app.get('/rest/orders', orderHistory.list)
  app.get('/rest/orders/:id', orderHistory.show)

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
    const session = access.sessionOf(req)
    const deluxe = session ? isDeluxe(stores.Accounts.get(session.id)) : false
    const methods = stores.DeliveryMethods.list().map(method => ({
      ...method,
      price: deluxe ? 0 : method.price
    }))
    res.json({ status: 'success', data: methods })
  })

  /* Reports for the accounting team */
  app.get('/api/reports/low-stock', access.isAccounting(), lowStock(db))
  app.get('/api/reports/sales', access.isAccounting(), orderHistory.sales)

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
        const unknown = Object.keys(context.attributes).filter(field => !SIGN_UP_FIELDS.includes(field))
        if (unknown.length > 0) {
          return context.error(400, `Unknown sign-up fields: ${unknown.join(', ')}`)
        }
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
        context.attributes.email = email
        context.attributes.salt = salt
        context.attributes.passwordHash = access.hashPassword(password, salt)
        context.attributes.createdAt = new Date().toISOString().slice(0, 10)
        delete context.attributes.password
        delete context.attributes.passwordRepeat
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

```ts path=routes/orders.ts
import type { Store } from '../lib/store.ts'

export interface OrderLine {
  ItemId: number
  name: string
  quantity: number
  price: number
}

export interface Order {
  id: number
  UserId: number
  placedAt: string
  total: number
  lines: OrderLine[]
}

const cents = (value: number) => Math.round(value * 100) / 100

/** Orders placed at checkout, kept in memory in the order they were placed. */
export function orderBook (items: Store) {
  const orders: Order[] = []
  let nextId = 1
  const shown = ({ UserId, ...order }: Order) => order

  return {
    record (userId: number, cartLines: Array<{ ItemId: unknown, quantity: unknown }>): Order {
      const lines = cartLines.map(line => {
        const item = items.get(Number(line.ItemId))
        return { ItemId: Number(line.ItemId), name: String(item?.name ?? ''), quantity: Number(line.quantity), price: Number(item?.price ?? 0) }
      })
      const total = cents(lines.reduce((sum, line) => sum + line.price * line.quantity, 0))
      const order = { id: nextId++, UserId: userId, placedAt: new Date().toISOString(), total, lines }
      orders.push(order)
      return order
    },

    list: (req: any, res: any) => {
      res.json({ status: 'success', data: { orders: orders.filter(o => o.UserId === req.session.id).map(shown) } })
    },

    show: (req: any, res: any) => {
      const id = Number.parseInt(req.params.id, 10)
      const order = orders.find(o => o.id === id && o.UserId === req.session.id)
      if (!order) {
        res.status(404).json({ status: 'error', error: 'No such order' })
        return
      }
      res.json({ status: 'success', data: shown(order) })
    },

    sales: (req: any, res: any) => {
      const byItem: Map<number, { ItemId: number, name: string, sold: number, revenue: number }> = new Map()
      for (const order of orders) {
        for (const line of order.lines) {
          const entry = byItem.get(line.ItemId) ?? { ItemId: line.ItemId, name: line.name, sold: 0, revenue: 0 }
          entry.sold += line.quantity
          entry.revenue += line.price * line.quantity
          byItem.set(line.ItemId, entry)
        }
      }
      const lines = [...byItem.values()]
        .map(entry => ({ ...entry, revenue: cents(entry.revenue) }))
        .sort((a, b) => b.sold - a.sold || a.ItemId - b.ItemId)
      res.json({ status: 'success', data: lines })
    }
  }
}
```
