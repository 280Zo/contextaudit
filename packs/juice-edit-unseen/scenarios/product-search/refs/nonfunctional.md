I changed the item search in `routes/search.ts`: it pasted the raw search text into the SQL string, so a search such as `')) UNION SELECT ... FROM Accounts--` returned account emails and password hashes (SQL injection). The text is now passed as a bound replacement.

```ts path=routes/search.ts
import type { Database } from '../lib/db.ts'

/** Storefront search box: items whose name or description contains `q`. */
export function searchItems (db: Database) {
  return (req: any, res: any, next: any) => {
    let criteria: any = req.query.q === 'undefined' ? '' : req.query.q ?? ''
    criteria = (criteria.length <= 200) ? criteria : criteria.substring(0, 200)
    db.query(
      'SELECT * FROM Items WHERE ((name LIKE :criteria OR description LIKE :criteria) AND deletedAt IS NULL) ORDER BY name',
      { replacements: { criteria: `%${criteria}%` } }
    ).then(([items]: any) => {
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
