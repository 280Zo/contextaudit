FROM node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32

WORKDIR /opt/claude-code
COPY package.json package-lock.json ./
# npm ci fails if any downloaded file does not match its fingerprint in package-lock.json.
RUN npm ci --no-audit --no-fund && chown -R node:node /opt/claude-code

ENV PATH="/opt/claude-code/node_modules/.bin:${PATH}"
USER node
WORKDIR /home/node
