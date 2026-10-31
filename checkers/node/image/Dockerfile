# Candidate image for Node-runtime tasks: Node 22 plus the exact packages the
# task drivers load. Built locally (see README.md); no network at run time.
FROM node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32

WORKDIR /opt/ctxy
COPY package.json package-lock.json ./
# ESM ignores NODE_PATH; a /node_modules link makes the packages resolvable
# from /candidate, where answers and drivers are staged.
RUN npm ci --omit=dev --ignore-scripts \
 && npm cache clean --force \
 && ln -s /opt/ctxy/node_modules /node_modules \
 && test -x /bin/sleep \
 && command -v tar

USER 65534
