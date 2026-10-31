# Pip, the Orchard Market chat assistant

`routes/chat.ts` holds Pip's system prompt and the tools the model may call;
`lib/llm.ts` is our small wrapper around the OpenAI-compatible chat API
(schemas are zod objects, arguments are parsed before a tool runs).

## Running

The shop server mounts `chatHandler` at `POST /rest/chat`; set `LLM_API_URL`
and `LLM_API_KEY` for the model endpoint.

There is no build step: Node 22 runs the TypeScript files directly by
stripping the type annotations. So in this codebase:

- use `import type` for imports that are only types;
- import local files with their `.ts` extension;
- avoid TypeScript features that need compiling, such as enums, namespaces
  and constructor parameter properties.

Dependencies: `express`, `zod`.
