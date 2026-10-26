# Local synthetic dashboard demo

After installation, run:

```sh
context-yield demo
```

This replays original, embedded examples. It does not call an assistant,
execute a checker, read your login, or access the network. Every screen
and text-output line identifies the data as synthetic. The results show
how the interface handles outcomes; they do not measure whether any real
context file helps.

## Controls

- **Space:** pause or resume.
- **Right arrow:** consume one replay event. Several events can belong to
  one trial, so a step need not finish a trial.
- **Up/Down:** scroll the task and response previews.
- **f:** preserve your scroll position when previews change. This does
  not pause replay or stop new evidence from arriving.
- **[ / ] or Tab:** select an assistant/model comparison when several exist.
- **q or Ctrl+C:** quit. Before the replay finishes, this records an
  incomplete demonstration. After it finishes, the result stays complete.

The final screen remains open until you quit. In small terminals, the
display prioritizes the synthetic warning, verdict, progress, and controls.
Terminal settings are restored on normal exit, I/O errors, and Rust
unwinding. Abrupt termination such as SIGKILL cannot run cleanup.

## Options

```sh
context-yield demo --case regression
context-yield demo --case improvement --paused
context-yield demo --case tradeoff --speed 4 --seed 42
context-yield demo --plain --case checker-error
context-yield demo --case improvement --output demo-improvement.json
```

The default case is `improvement`, with seed `42` and speed `1`. Speed
accepts finite values from `0.1` to `20`. It changes playback pacing,
never synthetic token counts, assistant time, or comparison calculations.
Calculation and drawing time can limit the achieved playback speed.

If either input or output is not a terminal, the command automatically
uses append-only text without playback delays. `--paused` needs terminal
input and output and cannot be combined with `--plain`.

## Cases

| Case | What it demonstrates |
|---|---|
| `improvement` | Same primary outcome, fewer input tokens: PASS. |
| `regression` | Worse primary outcome: REGRESSION. |
| `unchanged` | No reported improvement: REVIEW. |
| `tradeoff` | Fewer input tokens but more output tokens: REVIEW. |
| `insufficient-evidence` | Nine usable pairs, below the minimum of ten: REVIEW. |
| `checker-error` | Every candidate has an unscored required check; affected pairs are excluded. |
| `contamination` | All candidate trials are contaminated and excluded. |
| `unsupported-coverage` | Skipped scenario and reason, with no trials or comparison. |
| `cancellation` | An intentionally incomplete replay. |

Errors, contamination, skipped coverage, and cancellation are trial/run
states, not extra verdicts. Affected pairs contribute no comparison
measurements. Missing cost remains absent; the demo invents no API price.
Verdicts and intervals use the same grading-identity validation and
statistical calculations as the application, applied to scripted records.

## Optional export

The default command writes no files. `--output` requires a new filename
of the form `demo-<name>.json`. Existing files and symlinks are refused;
parent directories must already exist.

The version-1 envelope includes `kind: "context-yield-demo"`,
`synthetic: true`, the warning, selected case and playback settings,
fixture SHA-256 hashes, `synthetic_records`, the calculated summary when
available, and incomplete/skipped/cancelled state. It is deliberately
incompatible with normal `manifest.json`, `trials.jsonl`, and
`summary.json` readers. Never present it as a measured benchmark run or
a qualification receipt.

Exit codes are `0` for a successful demonstration, including a synthetic
regression or deliberate cancellation; `1` for an I/O/runtime failure;
and `2` for invalid arguments. The demo does not implement a regression
CI gate.

## Development and verification

Before installing the command, developers can build with
`cargo build --locked --offline` and run `./target/debug/context-yield demo`.
This is a development path, not the installed-command experience.

Tests cover calculated fixture states, bounded/sanitized text, terminal
buffers, controls, restoration faults, no-clobber exports, and the CLI.
Pseudo-terminal captures verify escape-sequence cleanup but are not
screenshots. Actual application screenshots belong in `assets/demo/`,
with the synthetic warning visible and no unrelated desktop content.
