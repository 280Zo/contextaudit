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
docker build -t context-yield/node-candidate:1 checkers/node/image
docker image inspect --format '{{.Id}}' context-yield/node-candidate:1
```

Scenarios pin the image by that id:

```toml
candidate_image = { name = "context-yield/node-candidate", digest = "sha256:..." }
```

A rebuild produces a new id. Every scenario that pins the old id must then be
re-pinned and re-qualified.

Image id (built 2026-10-30, express 4.22.3, serve-index 1.9.2, zod 3.25.76):
`sha256:59bb8b205400c00ebdf35883c46e50b16ec4ac19c204f1299310c3573a631dd3`

If the first command times out inside the container, run it again; on
2026-10-30 one attempt timed out and the next succeeded unchanged.
