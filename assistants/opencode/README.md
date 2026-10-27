# OpenCode image

Built and checked on 2026-10-27: OpenCode v2.1.3. The local Ollama smoke test
passed all three variants. See [usage and isolation details](../../docs/opencode.md).

This Linux x86-64 recipe pins OpenCode 2.1.3 and a Node 22 Alpine base by
digest. Node runs the socket forwarder; OpenCode uses the installed host
Ollama model through the gate. The image contains no accounts or credentials.

The official V2 package is `@opencode/cli`, not the V1 `opencode-ai` package.
This recipe installs only its matching `@opencode/cli-linux-x64-musl` binary
package, avoiding downloads for unrelated platforms. The runtime stage copies
only the executable, leaving npm caches and installation files behind.

## Generate the lockfile and build

From the repository root, in fish:

```fish
docker run --rm --user (id -u):(id -g) --env HOME=/tmp --mount type=bind,src="$PWD/assistants/opencode",dst=/recipe --workdir /recipe node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32 npm install --package-lock-only --ignore-scripts --no-audit --no-fund
docker build --pull=false -t context-yield/opencode:2.1.3 assistants/opencode
docker run --rm --network none context-yield/opencode:2.1.3 opencode --version
```

The checked-in lockfile is ready to use; the first command is only needed to
reproduce it. That command reads public npm metadata and writes
`package-lock.json` inside this folder. The build downloads the pinned binary and creates the
local image; it does not publish it or alter the host OpenCode installation.
The version check has no network and makes no model requests.

Registry integrity for `@opencode/cli-linux-x64-musl@2.1.3`, read on 2026-10-26
and matched against the generated lockfile:

```text
sha512-smzK7MfBqJgywgY28oQRG9/WHh7t0qYZlKj9r5oK5Wck7UkNhrenTUCZxxp3Vkbf9nvxez513ODinOCZ8EekAA==
```

Verify that value in the generated lockfile before building. npm also checks
it when fetching the package.

## Sources

- [Official download page](https://opencode.ai/download)
- [V2 installer and binary layout](https://opencode.ai/v2/install)
- [Pinned platform-package metadata](https://registry.npmjs.org/@opencode%2fcli-linux-x64-musl/2.1.3)
- [V2 model configuration](https://opencode.ai/v2/docs/models/)
- [V2 instruction files](https://opencode.ai/v2/docs/instructions/)
