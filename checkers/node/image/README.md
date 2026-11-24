# Node candidate image

Runs answers to Node-runtime tasks (`runtime = "node"`), such as
`packs/juice-edit`. It is Node 22 (TypeScript type stripping is on by default
in 22.23) plus the exact npm packages the task drivers load, listed with
pinned versions in `package.json` and locked with integrity hashes in
`package-lock.json`.

## Build (once, needs network)

```fish
docker run --rm -v "$PWD/checkers/node/image:/w" -w /w node:22-alpine \
  npm install --save-exact --package-lock-only --ignore-scripts express@4 serve-index@1 zod@3
docker build -t contextaudit/node-candidate:1 \
  --label contextaudit.recipe=<recipe hash> checkers/node/image
```

Scenarios pin the image by its recipe: the hash of `Dockerfile`,
`package.json` and `package-lock.json` (`contextaudit::recipe::recipe_hash`),
which the image carries as its `contextaudit.recipe` label:

```toml
candidate_image = { name = "contextaudit/node-candidate:1", recipe = "sha256:..." }
```

Before running, the tool checks the label and refuses on a mismatch. A
rebuild from the same recipe keeps the pin; changing any recipe file changes
the hash, and every scenario that pins it must then be re-pinned and
re-qualified.

Recipe hash (express 4.22.3, serve-index 1.9.2, zod 3.25.76):
`sha256:59e1fe032e8fc99d2fd286c9cb5b8202c9ace695f8f6267aa15e82b57d5dcc75`

If the first command times out inside the container, run it again; on
2026-10-30 one attempt timed out and the next succeeded unchanged.
