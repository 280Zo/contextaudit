# OpenCode with a local Ollama model

OpenCode runs in a fresh container for each trial and reads that trial's
`AGENTS.md` itself. Your host OpenCode configuration, credentials, skills and
sessions are not mounted or copied into the container. OpenCode V2 does not
read `CLAUDE.md` as a fallback; folders containing only that file are refused.

## Prerequisites

- Linux x86-64 with a local Docker daemon.
- Ollama already listening at `127.0.0.1:11434`, with your model installed.
- The images, from `contextaudit setup --assistant opencode` run once after
  `contextaudit pack add`. It builds `contextaudit/opencode:2.1.3` (see
  [the image recipe](../assistants/opencode/README.md)) and pulls the pinned
  Python checker/gate image. A missing image is reported before trials start;
  a run never pulls images or models.

## Try one task

Run `contextaudit models` to list the exact provider/model IDs advertised
by your host OpenCode profile. Ollama entries show the existing `--assistant`
selector and still require the model to be available on local Ollama.
Hosted entries show a separate selector, for example
`--assistant opencode-hosted=openai/gpt-6.2-astra`. This route requires a
Linux host with local Docker and an OpenCode version that exposes
stateless text generation (tested with 2.4.2). Sign into the provider
through your normal host OpenCode workflow first. The selected model
must also be available in the global OpenCode configuration.

Hosted trials use a text-only launcher in Docker that reads the staged
`AGENTS.md` and prepends it to the task. A private Unix socket forwards
one request to the exact selected model through the host's existing
OpenCode sign-in. The container receives no login files, chat history,
or provider credentials. OpenCode's stateless API does not return a
confirmed serving model or token and cost data, so the record carries
the requested selector and leaves those measurements unknown. The hosted
launcher is a different adapter from native OpenCode with Ollama.

This uses the `information-security` pack, installed with
`contextaudit pack add` from this repository's `packs/` folder (for example
`contextaudit pack add ./packs/information-security`). Use folders
holding your current and proposed `AGENTS.md` files:

```fish
contextaudit run --pack information-security --baseline ./before --candidate ./after --assistant opencode=llama3.1:8b --scenario cwe-089-order-search --trials 1 --backend docker --output ./contextaudit-runs
```

The model must match an installed Ollama name (`ollama list`). An omitted
`:latest` tag is accepted as the same model. This command runs three trials:
no context file, baseline, and candidate. One trial per variant is a smoke test,
not enough evidence to judge whether your file helps.

If the installed command predates this adapter, reinstall it from this
checkout with `cargo install --locked --path .`.

## Isolation

The OpenCode container has no network. A small forwarder inside it connects
only to a Unix socket mounted read-only at `/gate`. A separate unprivileged
helper container uses host networking to reach Ollama on loopback. Its gate
accepts chat requests only for the selected model, plus the allowed metadata
paths. Model downloads, deletion, creation, copying, pushing and other models
are refused and counted. The gate rejects duplicate or mixed-case model
selectors and forwards canonical JSON with the selected model fixed explicitly,
so upstream JSON-decoder differences cannot switch the model.

The shared socket directory has a private parent and restricted group access;
it is not world writable. Both containers and the directory are removed when
the trial finishes or the run shuts down. No host firewall or Ollama setting
is changed.

After each trial, while the model is still loaded, the tool asks Ollama which
context window it actually used for that model. A trial whose input and output
tokens reach 95% of that window, or whose window Ollama does not report, is
unscored rather than trusted. An Ollama server using a smaller default window
can otherwise cut the prompt silently, hiding part of the context file.

OpenCode's model limit is 32,768 tokens, with an 8,192-token output allowance.
The adapter never raises Ollama's context setting. Tools and automatic
compaction are disabled. Provider policy restricts requests to local Ollama;
no host login or paid-provider key is passed in.

## Results

The run folder contains the saved answers, `trials.jsonl`, and the normal
summary. Each trial records the gate's allowed/refused request counts.

Every independently graded task tells the assistant, in the same words for all
variants, to reply with the complete code in exactly one Python code block.
An answer without exactly one usable Python code block counts as a FAIL: the
independent checks run against an empty file in its place, and no part of the
answer is executed. `trials.jsonl` notes this in the trial's `error` field.

OpenCode 2.1.3's JSON stream contains text but does not emit the V1
`step_finish` usage events. The launcher reads token counts from the native
session export before removing the container. It preserves the last assistant
message and counts assistant messages as turns. Missing counts stay unknown;
local dollar cost is not inferred from an OpenCode catalog price.

Prompts go through closed stdin without shell expansion. A fixed session title
avoids a separate title-generation model request.

## Verification status

The built image reports OpenCode v2.1.3. A real-image test against a fake model
server confirms native `AGENTS.md` loading, unchanged prompt bytes, no tools in
the model request, and usage parsing. Docker isolation, refusal and cancellation
tests also pass.

On 2026-10-27, the first live Ollama smoke test ran one SQL task with
`llama3.1:8b`, once for each variant, using original synthetic context files.
All three answers passed the five functional and eight domain checks. Each
trial made one allowed chat request and no refused requests; answers and
usage were saved. No containers remained afterward. This confirms the local
path works, not that one context file is better than another.

Rootless Docker, user-namespace remapping, remote Docker daemons, paid providers
and LAN model servers have not been qualified by this adapter.
