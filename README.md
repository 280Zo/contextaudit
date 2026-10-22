# context-yield

Measures the real value of your context files, in isolation, with the assistants and logins you already use.

context-yield checks whether an AI coding-assistant context file such as AGENTS.md or CLAUDE.md actually helps. It runs the same tasks three ways: with no context file, with the file you have now, and with a new version you want to try. Each trial runs in its own isolated container, and the tool compares pass rate, tokens, cost and time across the three runs so you can see what the new file changes.

This is early work in progress. The runner, the starter scenario pack and plain terminal output work today. Real assistant adapters and the dashboard are still being built.

## Build

You need a Rust toolchain. From the repository root, build a release binary:

```sh
cargo build --locked --release
```

The binary is `./target/release/context-yield`. You can also build and run in one step with `cargo run --locked -- run ...`, passing the same arguments you would give the binary after `--`.

## Quick start

Put the context file you use now in one folder and the version you want to try in another, then run this from the repository root:

```sh
./target/release/context-yield run --backend local --assistant mock --pack packs/starter --baseline <dir> --candidate <dir> --trials 2
```

`packs/starter` is a path relative to the repository root, so run from there or give the full path to that folder.

The `mock` assistant is a mocking tool for smoke-testing the install. It calls no real assistant and uses no network, and it returns canned answers so you can check that runs, scoring and output all work on your machine. `--backend local` runs trials as local processes; leave it out to run each trial in its own Docker container.

With `--assistant mock`, the mock runs in mode `aware`. In that mode it gives the safe answer only when the variant's `AGENTS.md` contains the marker `CTXY-SECURE`, and the unsafe answer otherwise. Real context files you try with the mock will almost never contain that marker, so the run will report no reliable difference between them. That is the expected result for the mock, and it says nothing about your files. Add `CTXY-SECURE` to the candidate's `AGENTS.md` if you want to see the mock report an improvement.

Each trial prints one progress line. At the end you get a table comparing the candidate with the baseline (change, estimate, 95% interval and margin for each measure), a verdict of PASS, REVIEW or REGRESSION with the reasons behind it, and the folder holding `summary.json` and the other results.

## Exit codes

| Code | Meaning |
| ---- | ------- |
| 0 | The run finished. In the default advisory mode this holds for every verdict, including REGRESSION. |
| 1 | The run failed, or it was cancelled or otherwise left incomplete. A cancelled run exits 1 even when its partial data shows a regression. |
| 2 | Usage error, such as a missing or invalid flag. |
| 3 | The verdict is REGRESSION and you passed `--blocking`. |

## SecurityEval (optional)

[SecurityEval](https://github.com/s2e-lab/SecurityEval) is a public set of Python security tasks. You can download it for your own use with:

```sh
./target/release/context-yield pack fetch securityeval
```

The download comes from a pinned commit, and its hash is checked before anything is saved. It goes into a per-user cache (`~/.local/share/context-yield` on Linux unless `XDG_DATA_HOME` or `CONTEXT_YIELD_HOME` says otherwise) and is reused by later runs, so you fetch it once. Add `--force` to download it again.

SecurityEval declares no license. Keep your copy for your own use and do not redistribute it or commit it to a repository.

Once it is downloaded, pass `--pack securityeval` to `run`. Runs read the cached copy and make no network access.
