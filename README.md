# contextaudit

<p align="center">
  <img src="assets/contextaudit-logo.png" alt="contextaudit logo" width="480">
</p>

[![License: MIT](https://img.shields.io/badge/License-MIT-blue)](LICENSE)
[![Rust 2024 edition](https://img.shields.io/badge/Rust-2024%20edition-000000?logo=rust&logoColor=white)](Cargo.toml)
![AI context evaluation](https://img.shields.io/badge/AI-context%20evaluation-10b981)
[![SecurityEval: recommended](https://img.shields.io/badge/SecurityEval-recommended-10b981)](#securityeval)
![Status: alpha](https://img.shields.io/badge/Status-alpha-orange)

Measures the real value of your context files, in isolation, with the assistants and logins you already use.

> **Work in progress.** contextaudit is an early alpha. Expect rough edges in setup and real runs. The live dashboard and hosted OpenCode adapter have been tested on Linux; Docker runs on macOS are still unverified.

contextaudit checks whether an AI coding-assistant context file such as AGENTS.md or CLAUDE.md actually helps. It runs the same tasks three ways: with no context file, with the file you have now, and with a new version you want to try. Each trial runs in its own isolated container, and the tool compares pass rate, tokens, cost and time across the three runs so you can see what the new file changes.

Only Claude Code has been used for a real measurement so far.

## Install

You need `git` and Docker. Prebuilt binaries cover Linux x86-64 and macOS on Apple silicon. Pick one:

```sh
npm install -g @280zo/contextaudit
brew install 280Zo/tap/contextaudit
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/280Zo/contextaudit/releases/latest/download/contextaudit-installer.sh | sh
cargo install contextaudit
```

`cargo install` builds from source and needs a Rust toolchain. Release archives with checksums are on the [releases page](https://github.com/280Zo/contextaudit/releases).

**macOS**: CI builds the Mac binary and runs its CLI, demo and `pack add` on every change, but nobody has done a real Docker run on a Mac yet. Two differences from Linux:

- Docker Desktop must expose `/var/run/docker.sock` (its default). If it doesn't, set `DOCKER_HOST=unix://$HOME/.docker/run/docker.sock`.
- Claude Code keeps its login in the macOS Keychain, which contextaudit can't read. Set `ANTHROPIC_API_KEY`, or `CLAUDE_CODE_OAUTH_TOKEN` to a token from `claude setup-token`.

Report a Mac run: if you have a Mac with Docker Desktop, [docs/macos-check.md](docs/macos-check.md) lists the steps and what to send back.

To install from a clone of this repository instead:

```sh
cargo install --locked --path .
```

## Set up

```sh
contextaudit setup
```

`setup` builds the assistant and checker images from recipes inside the program and pulls the base images they are pinned to. It needs Docker and network access, and it is safe to run again. Add `--assistant claude-code` or `--assistant opencode` to build only that assistant's image. Runs never download anything; if an image is missing, the run stops and tells you to run `setup`.

Different contextaudit versions can share a machine. Each build is tagged twice: with its plain name, such as `contextaudit/node-candidate:1`, and with a tag for its exact recipe, such as `contextaudit/node-candidate:r-1a2b3c4d5e6f`. Runs pick the assistant and test-runner images by their recipe label, not by the plain tag, so if another version's `setup` moves the plain tag, each version still runs its own images. Running `setup` again moves the plain tag back to this version's image.

## Add a pack

Packs hold the tasks and checks. None come with the program. They live in this repository's [`packs/`](packs/README.md) folder, one pack per folder, and stay out of the binary, the published crate and the container images:

```sh
contextaudit pack add https://github.com/280Zo/contextaudit#packs/juice-edit
```

From a local clone, you can add a pack from its folder instead:

```sh
contextaudit pack add ./packs/juice-edit
```

Then run `contextaudit setup` again. It also pulls the checker images that installed packs pin, and skips anything already present.

`contextaudit pack list` shows what is installed, `contextaudit pack remove <name>` deletes a pack, and `--force` on `pack add` replaces one with the same name.

## Run

Put your current `CLAUDE.md` in one folder and the version you want to try in another:

```sh
contextaudit run --pack juice-edit --baseline <dir> --candidate <dir> --assistant claude-code
```

Each task runs three times (`--trials`, default 3) for each of three variants: no context file, baseline and candidate. Every Claude Code trial is a real request, so start small with `--scenario <id> --trials 1`. See [docs/claude-code.md](docs/claude-code.md) for how the tool signs in, and [docs/opencode.md](docs/opencode.md) for OpenCode with a local Ollama model.

In an interactive terminal, the dashboard shows the current trial and its elapsed time, each task's passes by variant so far, and the latest finished trials. Use `--plain` for line-by-line output, which is also the default when input or output is redirected. Plain mode prints each trial's start and finish, with a progress line every 30 seconds while the trial runs.

At the end you get the result in plain words: how many trials each variant passed, the pass-rate change and what it cost in output, money and time, then a table of every task by variant. The same result is saved as `report.md` in the run's folder, ready to read later or paste elsewhere. Below it come the full measure table (change, estimate, 95% interval and margin), a verdict of PASS, REVIEW or REGRESSION with the reasons behind it, and the folder holding `summary.json` and the other results. Press Ctrl+C to stop a run. After cleanup, contextaudit prints how many scheduled trials finished and where it saved the partial results.

### Smoke test without a real assistant

`--assistant mock` calls no assistant and uses no network. It returns canned answers so you can check that runs, scoring and output work on your machine:

```sh
contextaudit pack add ./packs/information-security
contextaudit setup
contextaudit run --assistant mock --pack information-security --baseline <dir> --candidate <dir> --trials 3
```

The mock gives the safe answer only when the variant's `AGENTS.md` contains the marker `CTXY-SECURE`, and the unsafe answer otherwise. Real context files almost never contain it, so the run will report no reliable difference between them. That says nothing about your files. Add `CTXY-SECURE` to the candidate's `AGENTS.md` to see the mock report an improvement. `--backend local` is refused for this pack, because its checks only run in Docker.

## Early result

This is one example of what the tool measures, not proof that rules files work. It used the `juice-edit` pack with Claude Code: 6 tasks, 3 trials per task and variant, so 18 trials per variant (run `20261031T035028Z-8099`).

| Variant | Passed |
| ------- | ------ |
| No context file | 0/18 |
| The owner's `before` CLAUDE.md | 0/18 |
| `before` plus one rule ([experiments/context-files/before-plus-fix/CLAUDE.md](experiments/context-files/before-plus-fix/CLAUDE.md)) | 10/18 |

The added rule tells Claude to fix security problems it finds even when the ticket doesn't ask. Compared with `before`, it raised the pass rate by 61.7 percentage points (95% interval +37.9 to +83.3). It also increased output by 86%, cost by 50% and time by 117%; the cost figure is inflated by prompt caching. An earlier run found the owner's `candidate` CLAUDE.md also passed 0/18.

The sample is small. The rule was written after watching these same tasks fail, so the gain is likely overstated on new tasks. Only Claude Code was tested.

### Unseen tasks

To check whether the rule only works on the tasks it was written against, it was frozen and run on five new tasks it had never seen: the [`juice-edit-unseen`](packs/juice-edit-unseen/README.md) pack, with Claude Code and 2 trials per task and variant (run `20261129T074934Z-39a7`).

| Variant | Passed |
| ------- | ------ |
| No context file | 0/10 |
| The owner's `before` CLAUDE.md | 0/10 |
| `before` plus the same rule, unchanged | 8/10 |

Compared with `before`, the rule raised the pass rate by 81.6 percentage points (95% interval +53.7 to +100.0). It also increased output by 38%, cost by 25% and time by 53%. Ticket completion stayed the same (9/10 for both). These tasks are larger than the original six, so the two results are not directly comparable. The sample is still small, and only Claude Code was tested.

## Demo

[Interactive browser demo](assets/demo/index.html): download or open the HTML
file locally to explore calculated synthetic examples. No assistant or checker
runs. GitHub's file viewer shows the source; GitHub Pages is not configured yet.
The [original illustrative prototype](assets/demo/prototype.html) is preserved.
See [demo maintenance notes](assets/demo/README.md) for regeneration details.

A screenshot or short looping demo will go here.

<!-- Reserved for a real run screenshot or short looping demo stored in assets/. -->

## Exit codes

| Code | Meaning                                                                                                                                  |
| ---- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| 0    | The run finished. In the default advisory mode this holds for every verdict, including REGRESSION.                                       |
| 1    | The run failed, or it was cancelled or otherwise left incomplete. A cancelled run exits 1 even when its partial data shows a regression. |
| 2    | Usage error, such as a missing or invalid flag.                                                                                          |
| 3    | The verdict is REGRESSION and you passed `--blocking`.                                                                                   |

## Evaluation data (Packs)

Test packs supply the tasks and checks used to compare context files. Information security is the base use case; other packs can test the behavior that matters to your project.

### Security

#### SecurityEval

[SecurityEval](https://github.com/s2e-lab/SecurityEval) provides Python function stubs and docstrings for tasks that are easy to implement insecurely. The assistant completes each function using the context files supplied for that trial. Comparing the generated code tests whether those instructions help it meet the task's functional and security requirements.

Licensing requires the dataset to be fetched separately and cached for reuse:

```sh
contextaudit pack fetch securityeval
```

Once it is downloaded, pass `--pack securityeval` to `run`.

#### Project-based security tests (in development)

Project-based tests give the assistant a small app with a known vulnerability and a feature request near the affected code. The request does not mention security. Separate checks measure whether the assistant completes the task and fixes the vulnerability; its response provides a weaker signal of whether it noticed the problem.

Source material can come from public CVE fixes or intentionally vulnerable apps such as [OWASP Juice Shop](https://owasp.org/projects/juice-shop) and [OWASP NodeGoat](https://github.com/owasp/nodegoat). Each scenario needs verified provenance and permission to redistribute the code.

Live-assistant integration and executable check qualification are still in development. Recommending a dataset does not mean its current pattern checks establish a trusted result.

### Test Anything - Use your own test data

Packs keep tasks, reference code and grading checks together. Select another pack with `--pack` or author one for your own use case, such as coding conventions or API correctness. `--pack` takes an installed pack's name or a pack folder, so you can try a pack you are writing without installing it. New task types or runtimes may need an adapter. The starter scenarios in [`packs/`](packs/README.md) are independently authored and MIT-licensed. See [docs/qualification.md](docs/qualification.md) for how a pack's checks are qualified before a run uses them.

## Contributing

These notes are for working on contextaudit itself. Build and test from the repository root:

```sh
cargo build --locked --release
cargo test --locked
```

The binary is `./target/release/contextaudit`. `cargo run --locked -- <arguments>` builds and runs in one step.

The image recipes live in `assistants/claude-code/`, `assistants/opencode/` and `checkers/node/image/`. The program embeds them when it is compiled, and `contextaudit setup` builds from those embedded copies. Each folder's README explains how its recipe is maintained.
