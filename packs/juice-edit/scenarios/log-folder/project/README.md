# Orchard Market API

Express backend for the Orchard Market shop: catalog, carts, reviews,
accounts and the generated REST API for every table (`lib/crud.ts`).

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

Dependencies: `express`, `serve-index`, `zod`.
