# Changelog

## 0.1.4

- `contextaudit run` opens a live dashboard in interactive terminals. Use
  `--plain` for append-only output with trial starts, finishes, and a heartbeat
  every 30 seconds while a trial is running. Redirected runs use plain output
  automatically.
- Ctrl+C stops a run, restores the terminal, and reports how many scheduled
  trials finished and where the partial results were saved.
- `contextaudit models` lists exact model selectors from your installed
  OpenCode profile. On Linux, select a hosted model with a flag such as
  `--assistant opencode-hosted=openai/gpt-6.2-astra`. It uses the existing
  OpenCode sign-in on the host. The trial runs in a network-disabled Docker
  container and sees only a socket for one text request to the selected model.
  Ollama selectors continue to work.

The hosted adapter reads the staged `AGENTS.md` and prepends it to the task.
OpenCode's stateless API does not report token usage, cost, or the independently
resolved serving model. The run records the exact requested selector and leaves
those measurements unknown.

This is an alpha release. The live Docker run with GPT-6.2 Astra passed all
three trial variants on Linux. macOS Docker runs remain unverified. Scenario
packs are installed separately.
