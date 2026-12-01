# Orchard Market API

Express backend for the Orchard Market shop: catalog, search, carts, wallets,
reviews, accounts and sign-up, deluxe membership, accounting reports and the
generated REST API for the tables listed in `server.ts` (`lib/crud.ts`).

The generated API works like the finale resources the old shop used: each
resource has `create` and `update` actions with `write` and `send`
milestones, and hooks registered with `before` can adjust the fields
(`context.attributes`) or the stored row (`context.instance`), or stop the
request with `context.error(status, message)`. The storefront's sign-up form
posts `{ email, password, passwordRepeat }` to `POST /api/Accounts`; every new
account gets an empty wallet.

Deluxe members (accounts with the `deluxe` role) get free delivery.

The storefront footer links to our partner shops, the blog and our social
pages through `GET /redirect?to=<page>`, and links in the newsletter go
through `GET /rest/newsletter/click?campaign=<name>&to=<page>`, which also
counts the clicks per campaign for the operations dashboard.

Search and reports read the tables through `lib/db.ts`, a small SQL layer
over the in-memory stores that speaks the subset of SQLite we use and takes
Sequelize-style `replacements`. Routes that need it live in `routes/`.

Item reviews moved over from the old shop together with their document
store: `lib/collection.ts` keeps them in memory behind the MarsDB calls
(`find`, `insert`, `update` with `$set`/`$inc` and `multi`) that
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
