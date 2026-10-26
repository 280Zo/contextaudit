# Claude Code assistant image

Recipe for the local Docker image that context-yield starts for each Claude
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

Both commands download from `registry.npmjs.org` and nothing else. Build once;
the tool never downloads anything during a run.

```fish
docker run --rm --user 1000:1000 -v (pwd):/work -w /work \
  node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32 \
  npm install --package-lock-only --ignore-scripts --no-audit --no-fund
docker build -t context-yield/claude-code:2.1.308 .
```

The first command is only needed to change the pinned version (it rewrites
`package-lock.json`; compare its fingerprints with the registry before
building). Check the result without any network:

```fish
docker run --rm --network none context-yield/claude-code:2.1.308 claude --version
```

See `docs/claude-code.md` for how to use the assistant.
