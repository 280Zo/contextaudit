# Measuring with Claude Code

`--assistant claude-code` runs the real Claude Code once per trial. Each trial
runs in a throwaway container with no internet. The container can talk only to
a small relay that forwards HTTPS to `api.anthropic.com` and refuses everything
else.

This is early. The parts that talk to Anthropic have only been checked against
documentation, not against a live run. See "What is not confirmed yet".

## Before you run it

1. **Docker must be running**, and these images must already be on your
   machine (nothing is downloaded for you; the run stops and tells you if one
   is missing):
   - the Python image the checks and the relay use (the run prints the exact
     `docker pull` line if it is absent);
   - the Claude Code image, built once from `assistants/claude-code/` (see the
     README there). It is tagged `context-yield/claude-code:2.1.308`. Do not
     publish it; Anthropic's license for Claude Code is "see README".
2. **Context files named `CLAUDE.md`** (or `.claude/CLAUDE.md`) in the baseline
   and candidate folders. Other file names are not read by Claude Code, so the
   tool does not install them.
3. **Something to sign in with.** You do not have to find or paste a token. The
   tool looks, in this order, and uses the first it finds:
   1. `ANTHROPIC_API_KEY` in your environment. Billed per token.
   2. `CLAUDE_CODE_OAUTH_TOKEN` in your environment: a long-lived token from
      `claude setup-token`, mainly for CI.
   3. An API key in the tool's config file, `~/.config/context-yield/config.toml`
      (or under `$XDG_CONFIG_HOME`):

      ```toml
      [claude-code]
      api_key = "sk-ant-..."
      ```

      The file must be a regular file only you can read (`chmod 600`). Otherwise
      the run stops. Billed per token.
   4. **Your existing Claude login** (after you have signed in with `claude`),
      only with your permission. On a terminal the tool asks:

      ```
      Use your Claude login for this run?
        1) No
        2) Short run (token valid 4 h 49 min)
        3) Long run (creates a 1-year token with `claude setup-token`, kept in memory)
      Choose [1]:
      ```

      In a script, choose in advance with `--claude-login short` or
      `--claude-login long`.

   The run prints which one it chose (never the secret) before anything starts.
   Exactly one credential is given to Claude Code, never two.

### What using your Claude login means

- Only its short-lived **access token** is read, from
  `~/.claude/.credentials.json` (or under `$CLAUDE_CONFIG_DIR`). Your renewal
  token is never copied out, your login file is never copied into a container
  and never changed, and there is no mount of your home folder.
- The token is placed in the environment of each trial's throwaway container and
  is gone when the container is removed. It is not written to results or logs
  and is stripped from any error message. Docker may keep its own metadata until
  the container is deleted, so this is not secure erasure.
- Because the container has no renewal token it cannot renew your login or
  change it on Anthropic's side, so your own Claude session is not affected.
- A short-lived token lasts hours. A short run is not offered when it has less
  than 20 minutes left; run `claude` once to refresh it, or choose a long run.
- A long run runs your own `claude setup-token`, which opens the browser for
  you to approve. Its output is shown with the token hidden. The token is kept
  in memory for this run only and never saved. Each long run creates a new
  one-year token on your account.
- On macOS Claude keeps the login in the Keychain instead of a file, so the
  short run is not available there. Use a long run or an API key.

## Run it

```fish
./target/release/context-yield run --assistant claude-code \
  --pack packs/information-security \
  --baseline <folder with your current CLAUDE.md> \
  --candidate <folder with the CLAUDE.md to try> \
  --trials 3
```

`--assistant claude-code=<model>` picks a model. Start with one task and one
trial: every trial is a real request.

## What is and is not isolated

- Each trial gets its own private network with no route out, plus its own
  relay. Nothing is shared between trials.
- The relay allows `CONNECT` to `api.anthropic.com` on port 443 only. A host
  name that points at a private or local address is refused. Counts of what was
  allowed and refused are saved with each trial (`network` in `trials.jsonl`).
- Claude Code runs text only: no tools, no saved session, no slash commands, no
  MCP servers, and none of your own `~/.claude` settings. Your credential is in
  that container's environment, which is why tools are switched off.
- The answer is then graded in separate containers, as for every assistant.

## Things to know

- Anthropic's help center says `claude -p` can use subscription limits. Their
  legal page says those limits assume ordinary individual use. Many trials is
  not ordinary use. Expect rate limits; keep early runs small.
- The cost shown is Claude Code's own estimate. On a subscription you are not
  billed per request; with an API key you are.
- The relay's allowed-host list is fixed in the program. Packs and command-line
  flags cannot change it.

## Confirmed by a live run (2026-10-26, Claude Code 2.1.308)

- A short-lived login token works in `CLAUDE_CODE_OAUTH_TOKEN`.
- `api.anthropic.com` alone is enough: each trial made 3 connections to it and
  none were refused.
- Claude Code runs with the temporary home folder, and its usage numbers are
  read correctly. Each trial took one turn.
- Claude Code reports almost all input as cached. The `input_tokens` measure
  and the `in=` progress figure therefore count uncached input plus cache reads
  and cache writes. The separate counts stay in `trials.jsonl`.

## Not confirmed yet

- The long run: what `claude setup-token` prints, and whether its token is
  recognised in the output (the tool looks for the `sk-ant-` prefix).
- That `--tools ""` really switches tools off. One turn per trial is consistent
  with that, but does not prove it.
