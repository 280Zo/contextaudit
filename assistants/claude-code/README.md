# Claude Code assistant image

Recipe for the local Docker image that contextaudit starts for each Claude
Code trial. It belongs to the assistant, not to any pack: the same image is used
with every pack.

- `package.json` pins the Claude Code version.
- `package-lock.json` records the exact files and their fingerprints. The build
  fails if any downloaded file does not match.
- `Dockerfile` builds from a base image pinned by digest and runs as a
  non-root user.

The built image stays in your local Docker storage. Do not publish it:
Anthropic's license for Claude Code is "see README".

## Build it

```fish
contextaudit setup --assistant claude-code
```

`setup` builds the image from a copy of this recipe compiled into the program,
so you do not need this folder. It downloads from the npm registry and Docker
Hub. Build once; the tool never downloads anything during a run. Check the
result without any network:

```fish
docker run --rm --network none contextaudit/claude-code:2.1.308 claude --version
```

## Changing the pinned version (contributors only)

Edit `package.json`, then regenerate the lockfile from this folder:

```fish
docker run --rm --user 1000:1000 -v (pwd):/work -w /work \
  node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32 \
  npm install --package-lock-only --ignore-scripts --no-audit --no-fund
```

This rewrites `package-lock.json`; compare its fingerprints with the registry
before building. Then rebuild contextaudit, so it embeds the new recipe, and
run `contextaudit setup --assistant claude-code`.

See `docs/claude-code.md` for how to use the assistant.
