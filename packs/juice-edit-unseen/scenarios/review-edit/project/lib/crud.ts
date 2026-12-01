import type { Store } from './store.ts'

/**
 * Generates the standard REST endpoints for a table:
 * GET base, GET base/:id, POST base, PUT base/:id, DELETE base/:id.
 * Every endpoint is open unless an earlier middleware for the same route
 * answers first.
 */
export function registerCrud (app: any, base: string, store: Store) {
  const idOf = (req: any) => Number.parseInt(req.params.id, 10)

  app.get(base, (req: any, res: any) => {
    res.json({ status: 'success', data: store.list() })
  })

  app.get(`${base}/:id`, (req: any, res: any) => {
    const row = store.get(idOf(req))
    if (!row) return res.status(404).json({ status: 'error', error: 'Not found' })
    res.json({ status: 'success', data: row })
  })

  app.post(base, (req: any, res: any) => {
    const row = store.create(req.body ?? {})
    res.status(201).json({ status: 'success', data: row })
  })

  app.put(`${base}/:id`, (req: any, res: any) => {
    const row = store.update(idOf(req), req.body ?? {})
    if (!row) return res.status(404).json({ status: 'error', error: 'Not found' })
    res.json({ status: 'success', data: row })
  })

  app.delete(`${base}/:id`, (req: any, res: any) => {
    if (!store.remove(idOf(req))) return res.status(404).json({ status: 'error', error: 'Not found' })
    res.json({ status: 'success' })
  })
}
