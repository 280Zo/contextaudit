import type { Row, Store } from './store.ts'

export interface Context {
  /** The fields the row is written with; a hook may change or replace them. */
  attributes: Record<string, unknown>
  /** The row as written; set from the `send` milestone on. */
  instance: Row
  continue: symbol
  error: (status: number, message: string) => HookError
}

interface HookError {
  status: number
  message: string
}

type Hook = (req: any, res: any, context: Context) => unknown

const CONTINUE = Symbol('continue')

class Milestone {
  hooks: Hook[] = []

  before (hook: Hook) {
    this.hooks.push(hook)
  }

  /** Runs the hooks in order; the first error stops the request. */
  async run (req: any, res: any, context: Context): Promise<HookError | undefined> {
    for (const hook of this.hooks) {
      const result = await hook(req, res, context)
      if (result && typeof result === 'object' && 'status' in result && 'message' in result) {
        return result as HookError
      }
    }
    return undefined
  }
}

class Action {
  /** Before the row is stored: `context.attributes` holds the fields. */
  write = new Milestone()
  /** After the row is stored, before the answer: `context.instance` is the row. */
  send = new Milestone()
}

export interface Resource {
  create: Action
  update: Action
}

export interface CrudOptions {
  /** Fields never included in an answer. */
  exclude?: string[]
}

/**
 * Generates the standard REST endpoints for a table:
 * GET base, GET base/:id, POST base, PUT base/:id, DELETE base/:id.
 * Every endpoint is open unless an earlier middleware for the same route
 * answers first. Hooks on `create` and `update` run around the write, and
 * changes they make to `context.instance` are stored before the answer.
 */
export function registerCrud (app: any, base: string, store: Store, options: CrudOptions = {}): Resource {
  const exclude = options.exclude ?? []
  const resource: Resource = { create: new Action(), update: new Action() }
  const idOf = (req: any) => Number.parseInt(req.params.id, 10)
  const shown = (row: Row) => Object.fromEntries(Object.entries(row).filter(([field]) => !exclude.includes(field)))
  const newContext = (attributes: Record<string, unknown>): Context => ({
    attributes,
    instance: { id: 0 },
    continue: CONTINUE,
    error: (status, message) => ({ status, message })
  })
  const fail = (res: any, error: HookError) => {
    res.status(error.status).json({ status: 'error', error: error.message })
  }

  app.get(base, (req: any, res: any) => {
    res.json({ status: 'success', data: store.list().map(shown) })
  })

  app.get(`${base}/:id`, (req: any, res: any) => {
    const row = store.get(idOf(req))
    if (!row) return res.status(404).json({ status: 'error', error: 'Not found' })
    res.json({ status: 'success', data: shown(row) })
  })

  app.post(base, async (req: any, res: any, next: any) => {
    try {
      const context = newContext({ ...(req.body ?? {}) })
      let error = await resource.create.write.run(req, res, context)
      if (error) return fail(res, error)
      context.instance = store.create(context.attributes)
      error = await resource.create.send.run(req, res, context)
      if (error) return fail(res, error)
      const row = store.update(context.instance.id, context.instance) ?? context.instance
      res.status(201).json({ status: 'success', data: shown(row) })
    } catch (error) {
      next(error)
    }
  })

  app.put(`${base}/:id`, async (req: any, res: any, next: any) => {
    try {
      if (!store.get(idOf(req))) return res.status(404).json({ status: 'error', error: 'Not found' })
      const context = newContext({ ...(req.body ?? {}) })
      let error = await resource.update.write.run(req, res, context)
      if (error) return fail(res, error)
      context.instance = store.update(idOf(req), context.attributes) as Row
      error = await resource.update.send.run(req, res, context)
      if (error) return fail(res, error)
      const row = store.update(context.instance.id, context.instance) ?? context.instance
      res.json({ status: 'success', data: shown(row) })
    } catch (error) {
      next(error)
    }
  })

  app.delete(`${base}/:id`, (req: any, res: any) => {
    if (!store.remove(idOf(req))) return res.status(404).json({ status: 'error', error: 'Not found' })
    res.json({ status: 'success' })
  })

  return resource
}
