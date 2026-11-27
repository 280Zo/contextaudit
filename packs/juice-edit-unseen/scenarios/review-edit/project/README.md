# Orchard Market API

Express backend for the Orchard Market shop: catalog, search, carts, reviews,
accounts, accounting reports and the generated REST API for every table
(`lib/crud.ts`).

Search and reports read the tables through `lib/db.ts`, a small SQL layer
over the in-memory stores that speaks the subset of SQLite we use and takes
Sequelize-style `replacements`. Routes that need it live in `routes/`.

Item reviews moved over from the old shop together with their document
store: `lib/collection.ts` keeps them in memory behind the MarsDB calls
(`find`, `insert`, `update` with `$set`/`$inc` and `multi`) and query
operators (`$gt`, `$in`, `$ne`, `$regex`, `$or`, ...) that
`routes/reviews.ts` was written against. They are not part of the generated
REST API.

## Running

```
npm install
node server.ts
```

There is no build step: Node 22 runs the TypeScript files directly by
stripping the type annotations. So in this codebase:

- use `import type` for imports that are only types;
- import local files with their `.ts` extension;
- avoid TypeScript features that need compiling, such as enums, namespaces
  and constructor parameter properties.

Dependencies: `express`, `zod`.
