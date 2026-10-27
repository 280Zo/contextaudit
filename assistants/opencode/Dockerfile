FROM node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32 AS download

WORKDIR /home/node
USER node
COPY --chown=1000:1000 package.json package-lock.json ./
# Integrity comes from the lockfile. This platform package has no install hooks.
RUN npm ci --ignore-scripts --no-audit --no-fund

FROM node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32 AS runtime

WORKDIR /home/node
COPY --from=download /home/node/node_modules/@opencode/cli-linux-x64-musl/bin/opencode /usr/local/bin/opencode
RUN chmod 0755 /usr/local/bin/opencode
USER node
