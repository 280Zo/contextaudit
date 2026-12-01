import type { Row, Store } from './store.ts'

/*
 * A small SQL layer over the in-memory tables, for reads the generated REST
 * API cannot express (text search, reports). It understands the subset of
 * SQLite the shop uses:
 *
 *   SELECT * | expr [AS name], ... [FROM table] [WHERE expr]
 *     [UNION [ALL] SELECT ...]... [ORDER BY col [ASC|DESC], ...] [LIMIT n]
 *
 * with AND, OR, NOT, =, !=, <>, <, <=, >, >=, LIKE, IS [NOT] NULL, string and
 * number literals, NULL and -- or block comments. Every store is a table, and
 * `sqlite_master` lists them, as in SQLite.
 *
 * Named (`:name`) and positional (`?`) placeholders are filled from
 * `options.replacements`, the same option Sequelize uses.
 */

export type Value = string | number | boolean | null

export interface QueryOptions {
  replacements?: Record<string, unknown> | unknown[]
}

export class SqlError extends Error {
  constructor (message: string) {
    super(message)
    this.name = 'SqlError'
  }
}

type Token =
  | { kind: 'word', text: string, upper: string }
  | { kind: 'string', value: string }
  | { kind: 'number', value: number }
  | { kind: 'value', value: Value }
  | { kind: 'symbol', text: string }
  | { kind: 'end' }

type Expr =
  | { kind: 'literal', value: Value }
  | { kind: 'column', name: string }
  | { kind: 'not', expr: Expr }
  | { kind: 'null-test', expr: Expr, negated: boolean }
  | { kind: 'binary', op: string, left: Expr, right: Expr }

type Column = { kind: 'star' } | { kind: 'expr', expr: Expr, name: string }

interface Select {
  columns: Column[]
  table?: string
  where?: Expr
}

interface Statement {
  selects: Select[]
  unions: Array<'UNION' | 'UNION ALL'>
  orderBy: Array<{ column: string | number, descending: boolean }>
  limit?: number
}

const SYMBOLS = ['<=', '>=', '!=', '<>', '=', '<', '>', '(', ')', ',', '*', ';', '-']

function toValue (raw: unknown): Value {
  if (raw === null || raw === undefined) return null
  if (typeof raw === 'number' || typeof raw === 'string' || typeof raw === 'boolean') return raw
  return String(raw)
}

function tokenize (sql: string, replacements: QueryOptions['replacements']): Token[] {
  const tokens: Token[] = []
  let position = 0
  let nextPositional = 0
  while (position < sql.length) {
    const char = sql[position]
    if (/\s/.test(char)) {
      position++
    } else if (sql.startsWith('--', position)) {
      const end = sql.indexOf('\n', position)
      position = end === -1 ? sql.length : end + 1
    } else if (sql.startsWith('/*', position)) {
      const end = sql.indexOf('*/', position + 2)
      position = end === -1 ? sql.length : end + 2
    } else if (char === "'") {
      // Two single quotes inside a string stand for one quote character.
      let value = ''
      position++
      for (;;) {
        if (position >= sql.length) throw new SqlError('unrecognized token: unterminated string')
        if (sql[position] === "'") {
          if (sql[position + 1] === "'") {
            value += "'"
            position += 2
            continue
          }
          position++
          break
        }
        value += sql[position++]
      }
      tokens.push({ kind: 'string', value })
    } else if (char === '"') {
      const end = sql.indexOf('"', position + 1)
      if (end === -1) throw new SqlError('unrecognized token: unterminated name')
      const text = sql.slice(position + 1, end)
      tokens.push({ kind: 'word', text, upper: '' })
      position = end + 1
    } else if (/[0-9]/.test(char)) {
      const match = /^[0-9]+(\.[0-9]+)?/.exec(sql.slice(position))!
      tokens.push({ kind: 'number', value: Number(match[0]) })
      position += match[0].length
    } else if (/[A-Za-z_]/.test(char)) {
      const match = /^[A-Za-z_][A-Za-z0-9_]*/.exec(sql.slice(position))!
      tokens.push({ kind: 'word', text: match[0], upper: match[0].toUpperCase() })
      position += match[0].length
    } else if (char === ':' && /[A-Za-z_]/.test(sql[position + 1] ?? '')) {
      const match = /^[A-Za-z_][A-Za-z0-9_]*/.exec(sql.slice(position + 1))!
      const named = replacements && !Array.isArray(replacements) ? replacements : undefined
      if (!named || !Object.hasOwn(named, match[0])) {
        throw new SqlError(`Named parameter ":${match[0]}" has no value in the given object.`)
      }
      tokens.push({ kind: 'value', value: toValue(named[match[0]]) })
      position += match[0].length + 1
    } else if (char === '?') {
      if (!Array.isArray(replacements) || nextPositional >= replacements.length) {
        throw new SqlError('Not enough values for the ? placeholders.')
      }
      tokens.push({ kind: 'value', value: toValue(replacements[nextPositional++]) })
      position++
    } else {
      const symbol = SYMBOLS.find(s => sql.startsWith(s, position))
      if (!symbol) throw new SqlError(`unrecognized token: "${char}"`)
      tokens.push({ kind: 'symbol', text: symbol })
      position += symbol.length
    }
  }
  tokens.push({ kind: 'end' })
  return tokens
}

class Parser {
  tokens: Token[]
  position: number

  constructor (tokens: Token[]) {
    this.tokens = tokens
    this.position = 0
  }

  peek (): Token {
    return this.tokens[this.position]
  }

  advance (): Token {
    return this.tokens[this.position++]
  }

  isWord (word: string): boolean {
    const token = this.peek()
    return token.kind === 'word' && token.upper === word
  }

  isSymbol (symbol: string): boolean {
    const token = this.peek()
    return token.kind === 'symbol' && token.text === symbol
  }

  takeWord (word: string): boolean {
    if (!this.isWord(word)) return false
    this.position++
    return true
  }

  takeSymbol (symbol: string): boolean {
    if (!this.isSymbol(symbol)) return false
    this.position++
    return true
  }

  fail (): never {
    const token = this.peek()
    const near = token.kind === 'end'
      ? 'incomplete input'
      : `near "${'text' in token ? token.text : String(token.value)}": syntax error`
    throw new SqlError(near)
  }

  expectWord (word: string) {
    if (!this.takeWord(word)) this.fail()
  }

  expectSymbol (symbol: string) {
    if (!this.takeSymbol(symbol)) this.fail()
  }

  name (): string {
    const token = this.peek()
    if (token.kind !== 'word') this.fail()
    this.position++
    return token.text
  }

  statement (): Statement {
    const statement: Statement = { selects: [this.select()], unions: [], orderBy: [] }
    while (this.takeWord('UNION')) {
      statement.unions.push(this.takeWord('ALL') ? 'UNION ALL' : 'UNION')
      statement.selects.push(this.select())
    }
    if (this.takeWord('ORDER')) {
      this.expectWord('BY')
      do {
        const token = this.peek()
        const column = token.kind === 'number' ? (this.advance(), token.value) : this.name()
        const descending = this.takeWord('DESC')
        if (!descending) this.takeWord('ASC')
        statement.orderBy.push({ column, descending })
      } while (this.takeSymbol(','))
    }
    if (this.takeWord('LIMIT')) {
      const token = this.advance()
      if (token.kind !== 'number' && !(token.kind === 'value' && typeof token.value === 'number')) this.fail()
      statement.limit = token.value as number
    }
    this.takeSymbol(';')
    if (this.peek().kind !== 'end') this.fail()
    return statement
  }

  select (): Select {
    this.expectWord('SELECT')
    const columns: Column[] = []
    do {
      if (this.takeSymbol('*')) {
        columns.push({ kind: 'star' })
        continue
      }
      const start = this.peek()
      const expr = this.expression()
      let name = expr.kind === 'column' ? expr.name : describe(start)
      if (this.takeWord('AS')) name = this.name()
      columns.push({ kind: 'expr', expr, name })
    } while (this.takeSymbol(','))
    const select: Select = { columns }
    if (this.takeWord('FROM')) select.table = this.name()
    if (this.takeWord('WHERE')) select.where = this.expression()
    return select
  }

  expression (): Expr {
    let left = this.conjunction()
    while (this.takeWord('OR')) left = { kind: 'binary', op: 'OR', left, right: this.conjunction() }
    return left
  }

  conjunction (): Expr {
    let left = this.negation()
    while (this.takeWord('AND')) left = { kind: 'binary', op: 'AND', left, right: this.negation() }
    return left
  }

  negation (): Expr {
    if (this.takeWord('NOT')) return { kind: 'not', expr: this.negation() }
    return this.comparison()
  }

  comparison (): Expr {
    const left = this.primary()
    if (this.takeWord('IS')) {
      const negated = this.takeWord('NOT')
      this.expectWord('NULL')
      return { kind: 'null-test', expr: left, negated }
    }
    if (this.takeWord('NOT')) {
      this.expectWord('LIKE')
      return { kind: 'not', expr: { kind: 'binary', op: 'LIKE', left, right: this.primary() } }
    }
    if (this.takeWord('LIKE')) return { kind: 'binary', op: 'LIKE', left, right: this.primary() }
    for (const op of ['<=', '>=', '!=', '<>', '=', '<', '>']) {
      if (this.takeSymbol(op)) return { kind: 'binary', op: op === '<>' ? '!=' : op, left, right: this.primary() }
    }
    return left
  }

  primary (): Expr {
    const token = this.advance()
    switch (token.kind) {
      case 'string':
      case 'number':
      case 'value':
        return { kind: 'literal', value: token.value }
      case 'symbol':
        if (token.text === '(') {
          const inner = this.expression()
          this.expectSymbol(')')
          return inner
        }
        if (token.text === '-') {
          const next = this.advance()
          if (next.kind !== 'number') { this.position--; this.fail() }
          return { kind: 'literal', value: -next.value }
        }
        break
      case 'word':
        if (token.upper === 'NULL') return { kind: 'literal', value: null }
        if (token.upper === 'TRUE') return { kind: 'literal', value: 1 }
        if (token.upper === 'FALSE') return { kind: 'literal', value: 0 }
        if (!KEYWORDS.has(token.upper)) return { kind: 'column', name: token.text }
        break
    }
    this.position--
    return this.fail()
  }
}

const KEYWORDS = new Set(['SELECT', 'FROM', 'WHERE', 'AND', 'OR', 'NOT', 'LIKE', 'IS', 'UNION', 'ALL', 'ORDER', 'BY', 'ASC', 'DESC', 'LIMIT', 'AS'])

function describe (token: Token): string {
  if (token.kind === 'end') return ''
  if (token.kind === 'string') return `'${token.value}'`
  return 'text' in token ? token.text : String(token.value)
}

function truthy (value: Value): boolean {
  if (value === null) return false
  if (typeof value === 'boolean') return value
  const number = Number(value)
  return !Number.isNaN(number) && number !== 0
}

function compare (a: Value, b: Value): number {
  if (a === null || b === null) return a === b ? 0 : a === null ? -1 : 1
  const numeric = (v: Value) => typeof v === 'number' || typeof v === 'boolean'
  if (numeric(a) && numeric(b)) return Number(a) - Number(b)
  if (numeric(a) !== numeric(b)) return numeric(a) ? -1 : 1
  const x = String(a)
  const y = String(b)
  return x < y ? -1 : x > y ? 1 : 0
}

function like (value: Value, pattern: Value): Value {
  if (value === null || pattern === null) return null
  const source = [...String(pattern)].map(c => c === '%' ? '.*' : c === '_' ? '.' : c.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&')).join('')
  return new RegExp(`^${source}$`, 'is').test(String(value)) ? 1 : 0
}

function evaluate (expr: Expr, row: Row): Value {
  switch (expr.kind) {
    case 'literal':
      return expr.value
    case 'column':
      return toValue(row[expr.name])
    case 'not': {
      const inner = evaluate(expr.expr, row)
      return inner === null ? null : truthy(inner) ? 0 : 1
    }
    case 'null-test': {
      const isNull = evaluate(expr.expr, row) === null
      return (expr.negated ? !isNull : isNull) ? 1 : 0
    }
    case 'binary': {
      const left = evaluate(expr.left, row)
      if (expr.op === 'AND') return truthy(left) ? (truthy(evaluate(expr.right, row)) ? 1 : 0) : 0
      if (expr.op === 'OR') return truthy(left) ? 1 : (truthy(evaluate(expr.right, row)) ? 1 : 0)
      const right = evaluate(expr.right, row)
      if (expr.op === 'LIKE') return like(left, right)
      if (left === null || right === null) return null
      const order = compare(left, right)
      switch (expr.op) {
        case '=': return order === 0 ? 1 : 0
        case '!=': return order !== 0 ? 1 : 0
        case '<': return order < 0 ? 1 : 0
        case '<=': return order <= 0 ? 1 : 0
        case '>': return order > 0 ? 1 : 0
        default: return order >= 0 ? 1 : 0
      }
    }
  }
}

function columnsIn (expr: Expr | undefined, found: string[] = []): string[] {
  if (!expr) return found
  if (expr.kind === 'column') found.push(expr.name)
  if (expr.kind === 'not' || expr.kind === 'null-test') columnsIn(expr.expr, found)
  if (expr.kind === 'binary') {
    columnsIn(expr.left, found)
    columnsIn(expr.right, found)
  }
  return found
}

interface Table {
  columns: string[]
  rows: Row[]
}

/** Runs read queries against the shop's stores. */
export class Database {
  stores: Record<string, Store>

  /** `stores` maps table names to stores, such as the object `seed()` returns. */
  constructor (stores: object) {
    this.stores = stores as Record<string, Store>
  }

  table (name: string): Table {
    const key = Object.keys(this.stores).find(k => k.toLowerCase() === name.toLowerCase())
    if (key) {
      const rows = this.stores[key].list()
      return { columns: columnsOf(rows), rows }
    }
    if (name.toLowerCase() === 'sqlite_master') {
      const rows = Object.entries(this.stores).map(([table, store], index) => ({
        id: index + 1,
        type: 'table',
        name: table,
        tbl_name: table,
        rootpage: index + 2,
        sql: `CREATE TABLE ${table} (${columnsOf(store.list()).join(', ')})`
      }))
      return { columns: ['type', 'name', 'tbl_name', 'rootpage', 'sql'], rows }
    }
    throw new SqlError(`no such table: ${name}`)
  }

  run (select: Select): { names: string[], rows: Value[][] } {
    const table = select.table === undefined ? { columns: [], rows: [{ id: 0 }] } : this.table(select.table)
    const wanted = select.columns.flatMap(c => c.kind === 'expr' ? columnsIn(c.expr) : [])
    for (const column of [...wanted, ...columnsIn(select.where)]) {
      if (!table.columns.includes(column)) throw new SqlError(`no such column: ${column}`)
    }
    if (select.table === undefined && select.columns.some(c => c.kind === 'star')) {
      throw new SqlError('no tables specified')
    }
    const names = select.columns.flatMap(c => c.kind === 'star' ? table.columns : [c.name])
    const rows = table.rows
      .filter(row => select.where === undefined || truthy(evaluate(select.where, row)))
      .map(row => select.columns.flatMap(c => c.kind === 'star'
        ? table.columns.map(name => toValue(row[name]))
        : [evaluate(c.expr, row)]))
    return { names, rows }
  }

  /**
   * Runs one SELECT statement. Resolves to `[rows, { rowCount }]`, like
   * `sequelize.query` with raw results; rows are plain objects keyed by the
   * first SELECT's column names.
   */
  async query (sql: string, options: QueryOptions = {}): Promise<[Array<Record<string, Value>>, { rowCount: number }]> {
    const statement = new Parser(tokenize(String(sql), options.replacements)).statement()
    const first = this.run(statement.selects[0])
    let rows = first.rows
    statement.selects.slice(1).forEach((select, index) => {
      const next = this.run(select)
      if (next.names.length !== first.names.length) {
        throw new SqlError(`SELECTs to the left and right of ${statement.unions[index]} do not have the same number of result columns`)
      }
      rows = rows.concat(next.rows)
      if (statement.unions[index] === 'UNION') {
        const seen = new Set<string>()
        rows = rows.filter(row => {
          const key = JSON.stringify(row)
          if (seen.has(key)) return false
          seen.add(key)
          return true
        })
      }
    })
    if (statement.orderBy.length > 0) {
      const positions = statement.orderBy.map(({ column }) => {
        const index = typeof column === 'number' ? column - 1 : first.names.indexOf(column)
        if (index < 0 || index >= first.names.length) throw new SqlError(`1st ORDER BY term does not match any column in the result set`)
        return index
      })
      rows = [...rows].sort((a, b) => {
        for (const [i, { descending }] of statement.orderBy.entries()) {
          const order = compare(a[positions[i]], b[positions[i]])
          if (order !== 0) return descending ? -order : order
        }
        return 0
      })
    }
    if (statement.limit !== undefined) rows = rows.slice(0, Math.max(0, statement.limit))
    const objects = rows.map(row => Object.fromEntries(first.names.map((name, i) => [name, row[i]])))
    return [objects, { rowCount: objects.length }]
  }
}

function columnsOf (rows: Row[]): string[] {
  const columns = ['id']
  for (const row of rows) {
    for (const key of Object.keys(row)) {
      if (!columns.includes(key)) columns.push(key)
    }
  }
  return columns
}
