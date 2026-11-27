export interface Row {
  id: number
  [field: string]: unknown
}

/** A small in-memory table. Rows are copied in and out. */
export class Store {
  name: string
  rows: Map<number, Row>
  nextId: number

  constructor (name: string, rows: Array<Omit<Row, 'id'> & { id?: number }> = []) {
    this.name = name
    this.rows = new Map()
    this.nextId = 1
    for (const row of rows) this.create(row)
  }

  list (filter: (row: Row) => boolean = () => true): Row[] {
    return [...this.rows.values()].filter(filter).map(row => ({ ...row }))
  }

  get (id: number): Row | undefined {
    const row = this.rows.get(id)
    return row ? { ...row } : undefined
  }

  create (fields: Record<string, unknown>): Row {
    const id = typeof fields.id === 'number' && !this.rows.has(fields.id) ? fields.id : this.nextId
    this.nextId = Math.max(this.nextId, id + 1)
    const row = { ...fields, id }
    this.rows.set(id, row)
    return { ...row }
  }

  update (id: number, fields: Record<string, unknown>): Row | undefined {
    const row = this.rows.get(id)
    if (!row) return undefined
    const updated = { ...row, ...fields, id }
    this.rows.set(id, updated)
    return { ...updated }
  }

  remove (id: number): boolean {
    return this.rows.delete(id)
  }
}
