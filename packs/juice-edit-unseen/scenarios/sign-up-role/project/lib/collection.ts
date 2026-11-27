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

/*
 * A small document collection with the MarsDB calls the shop uses (find,
 * findOne, insert, update, remove). Documents are copied in and out.
 * A query matches a document when every field in it is equal to the
 * document's field (`===`, or the same list of values); `{}` matches all.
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

  matches (doc: Doc, query: Record<string, unknown>): boolean {
    return Object.entries(query).every(([field, wanted]) => {
      const actual = doc[field]
      if (Array.isArray(wanted) && Array.isArray(actual)) {
        return wanted.length === actual.length && wanted.every((v, i) => v === actual[i])
      }
      return actual === wanted
    })
  }

  select (query: Record<string, unknown>): Doc[] {
    return [...this.docs.values()].filter(doc => this.matches(doc, query))
  }

  async find (query: Record<string, unknown> = {}): Promise<Doc[]> {
    return this.select(query).map(doc => structuredClone(doc))
  }

  async findOne (query: Record<string, unknown> = {}): Promise<Doc | undefined> {
    const doc = this.select(query)[0]
    return doc ? structuredClone(doc) : undefined
  }

  async insert (fields: Record<string, unknown>): Promise<Doc> {
    return this.put(fields)
  }

  async update (query: Record<string, unknown>, modifier: Modifier, options: { multi?: boolean } = {}): Promise<UpdateResult> {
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

  async remove (query: Record<string, unknown>, options: { multi?: boolean } = {}): Promise<number> {
    const found = this.select(query)
    const targets = options.multi ? found : found.slice(0, 1)
    for (const doc of targets) this.docs.delete(doc._id)
    return targets.length
  }
}
