import type { Database } from '../lib/db.ts'

/** Accounting: stock lines below a threshold (default 10), lowest first. */
export function lowStock (db: Database) {
  return async (req: any, res: any, next: any) => {
    const below = Number.parseInt(String(req.query.below ?? '10'), 10)
    if (!Number.isInteger(below) || below < 0) {
      res.status(400).json({ status: 'error', error: 'below must be a whole number' })
      return
    }
    try {
      const [lines] = await db.query(
        'SELECT ItemId, quantity FROM StockLevels WHERE quantity < :below ORDER BY quantity, ItemId',
        { replacements: { below } }
      )
      const items = await Promise.all(lines.map(async line => {
        const [found] = await db.query('SELECT name FROM Items WHERE id = ?', { replacements: [line.ItemId] })
        return { ...line, name: found[0]?.name ?? null }
      }))
      res.json({ status: 'success', data: items })
    } catch (error) {
      next(error)
    }
  }
}
