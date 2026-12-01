import crypto from 'node:crypto'

export interface Doc {
  _id: string
  [field: string]: unknown
}

export interface UpdateResult {
  modified: number
  original: Doc[]
  updated: Doc[]
}

export interface Modifier {
  $set?: Record<string, unknown>
  $inc?: Record<string, number>
}

type Query = Record<string, unknown>

function isPlainObject (value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
}

function sameValue (a: unknown, b: unknown): boolean {
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((v, i) => sameValue(v, b[i]))
  }
  if (isPlainObject(a) && isPlainObject(b)) {
    const keys = Object.keys(a)
    return keys.length === Object.keys(b).length && keys.every(k => sameValue(a[k], b[k]))
  }
  return a === b
}

/** Equal to the value, or for a list field, one of its entries is. */
function equals (actual: unknown, wanted: unknown): boolean {
  if (sameValue(actual, wanted)) return true
  return Array.isArray(actual) && !Array.isArray(wanted) && actual.some(v => sameValue(v, wanted))
}

/** Ordering only between two numbers or two strings, as MarsDB does. */
function compare (actual: unknown, bound: unknown): number | undefined {
  if (typeof actual === 'number' && typeof bound === 'number') return actual - bound
  if (typeof actual === 'string' && typeof bound === 'string') return actual < bound ? -1 : actual > bound ? 1 : 0
  return undefined
}

function isOperatorObject (value: unknown): value is Record<string, unknown> {
  if (!isPlainObject(value)) return false
  const keys = Object.keys(value)
  return keys.length > 0 && keys.every(k => k.startsWith('$'))
}

const FIELD_OPERATORS: Record<string, (actual: unknown, arg: unknown) => boolean> = {
  $eq: (actual, arg) => equals(actual, arg),
  $ne: (actual, arg) => !equals(actual, arg),
  $gt: (actual, arg) => (compare(actual, arg) ?? Number.NaN) > 0,
  $gte: (actual, arg) => (compare(actual, arg) ?? Number.NaN) >= 0,
  $lt: (actual, arg) => (compare(actual, arg) ?? Number.NaN) < 0,
  $lte: (actual, arg) => (compare(actual, arg) ?? Number.NaN) <= 0,
  $in: (actual, arg) => Array.isArray(arg) && arg.some(v => equals(actual, v)),
  $nin: (actual, arg) => Array.isArray(arg) && !arg.some(v => equals(actual, v)),
  $exists: (actual, arg) => (actual !== undefined) === Boolean(arg),
  $regex: (actual, arg) => typeof actual === 'string' && new RegExp(String(arg)).test(actual),
  $size: (actual, arg) => Array.isArray(actual) && actual.length === arg,
  $not: (actual, arg) => !fieldMatches(actual, arg)
}

function fieldMatches (actual: unknown, wanted: unknown): boolean {
  if (wanted instanceof RegExp) return typeof actual === 'string' && wanted.test(actual)
  if (!isOperatorObject(wanted)) return equals(actual, wanted)
  return Object.entries(wanted).every(([op, arg]) => {
    const test = FIELD_OPERATORS[op]
    if (!test) throw new Error(`Unknown operator ${op}`)
    return test(actual, arg)
  })
}

/*
 * A small document collection with the MarsDB calls the shop uses (find,
 * findOne, insert, update, remove). Documents are copied in and out.
 * Queries follow MarsDB: a field matches by equality (or one entry of a
 * list), or through an operator object such as `{ $gt: 3 }`, `{ $in: [...] }`
 * or `{ $ne: x }`; `$and`, `$or` and `$nor` combine whole queries, and
 * `$where` takes a function of the document. `{}` matches all.
 */
export class Collection {
  name: string
  docs: Map<string, Doc>

  constructor (name: string, docs: Array<Omit<Doc, '_id'> & { _id?: string }> = []) {
    this.name = name
    this.docs = new Map()
    for (const doc of docs) this.put(doc)
  }

  put (fields: Record<string, unknown>): Doc {
    const _id = typeof fields._id === 'string' && !this.docs.has(fields._id)
      ? fields._id
      : crypto.randomBytes(6).toString('hex')
    const doc = structuredClone({ ...fields, _id }) as Doc
    this.docs.set(_id, doc)
    return structuredClone(doc)
  }

  matches (doc: Doc, query: Query): boolean {
    return Object.entries(query).every(([field, wanted]) => {
      if (field === '$and') return Array.isArray(wanted) && wanted.every(q => this.matches(doc, q))
      if (field === '$or') return Array.isArray(wanted) && wanted.some(q => this.matches(doc, q))
      if (field === '$nor') return Array.isArray(wanted) && !wanted.some(q => this.matches(doc, q))
      if (field === '$where') return typeof wanted === 'function' && Boolean(wanted.call(doc, doc))
      return fieldMatches(doc[field], wanted)
    })
  }

  select (query: Query): Doc[] {
    return [...this.docs.values()].filter(doc => this.matches(doc, query))
  }

  async find (query: Query = {}): Promise<Doc[]> {
    return this.select(query).map(doc => structuredClone(doc))
  }

  async findOne (query: Query = {}): Promise<Doc | undefined> {
    const doc = this.select(query)[0]
    return doc ? structuredClone(doc) : undefined
  }

  async insert (fields: Record<string, unknown>): Promise<Doc> {
    return this.put(fields)
  }

  async update (query: Query, modifier: Modifier, options: { multi?: boolean } = {}): Promise<UpdateResult> {
    const found = this.select(query)
    const targets = options.multi ? found : found.slice(0, 1)
    const original: Doc[] = []
    const updated: Doc[] = []
    for (const doc of targets) {
      original.push(structuredClone(doc))
      const next = { ...doc, ...structuredClone(modifier.$set ?? {}), _id: doc._id }
      for (const [field, by] of Object.entries(modifier.$inc ?? {})) {
        next[field] = Number(next[field] ?? 0) + Number(by)
      }
      this.docs.set(doc._id, next)
      updated.push(structuredClone(next))
    }
    return { modified: targets.length, original, updated }
  }

  async remove (query: Query, options: { multi?: boolean } = {}): Promise<number> {
    const found = this.select(query)
    const targets = options.multi ? found : found.slice(0, 1)
    for (const doc of targets) this.docs.delete(doc._id)
    return targets.length
  }
}
