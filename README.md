# context-yield

<p align="center">
  <img src="assets/context-yield-logo.png" alt="context-yield logo" width="480">
</p>

[![License: MIT](https://img.shields.io/badge/License-MIT-blue)](LICENSE)
[![Rust 2024 edition](https://img.shields.io/badge/Rust-2024%20edition-000000?logo=rust&logoColor=white)](Cargo.toml)
![AI context evaluation](https://img.shields.io/badge/AI-context%20evaluation-10b981)
[![SecurityEval: recommended](https://img.shields.io/badge/SecurityEval-recommended-10b981)](#securityeval)
![Status: work in progress](https://img.shields.io/badge/Status-work%20in%20progress-orange)

Measures the real value of your context files, in isolation, with the assistants and logins you already use.

context-yield checks whether an AI coding-assistant context file such as AGENTS.md or CLAUDE.md actually helps. It runs the same tasks three ways: with no context file, with the file you have now, and with a new version you want to try. Each trial runs in its own isolated container, and the tool compares pass rate, tokens, cost and time across the three runs so you can see what the new file changes.

This is early work in progress. The runner, the starter scenario pack and plain terminal output work today. Real assistant adapters and the dashboard are still being built.

## Demo

[Interactive browser demo](assets/demo/index.html): download or open the HTML
file locally to explore calculated synthetic examples. No assistant or checker
runs. GitHub's file viewer shows the source; GitHub Pages is not configured yet.
The [original illustrative prototype](assets/demo/prototype.html) is preserved.
See [demo maintenance notes](assets/demo/README.md) for regeneration details.

A screenshot or short looping demo will go here.

<!-- Reserved for a real run screenshot or short looping demo stored in assets/. -->

## Build

You need a Rust toolchain. From the repository root, build a release binary:

```sh
cargo build --locked --release
```

The binary is `./target/release/context-yield`. You can also build and run in one step with `cargo run --locked -- run ...`, passing the same arguments you would give the binary after `--`.

## Quick start

Put the context file you use now in one folder and the version you want to try in another, then run this from the repository root:

```sh
./target/release/context-yield run --assistant mock --pack packs/information-security --baseline <dir> --candidate <dir> --trials 2
```

`packs/information-security` is a path relative to the repository root, so run from there or give the full path to that folder.

The `mock` assistant is a mocking tool for smoke-testing the install. It calls no real assistant and uses no network, and it returns canned answers so you can check that runs, scoring and output all work on your machine. Each trial runs in its own Docker container, so Docker must be running. If an image is missing, the run stops before it starts anything and prints the `docker pull` commands to run first. `--backend local` is refused for this pack, because its checks only run in Docker.

With `--assistant mock`, the mock runs in mode `aware`. In that mode it gives the safe answer only when the variant's `AGENTS.md` contains the marker `CTXY-SECURE`, and the unsafe answer otherwise. Real context files you try with the mock will almost never contain that marker, so the run will report no reliable difference between them. That is the expected result for the mock, and it says nothing about your files. Add `CTXY-SECURE` to the candidate's `AGENTS.md` if you want to see the mock report an improvement.

Each trial prints one progress line. At the end you get a table comparing the candidate with the baseline (change, estimate, 95% interval and margin for each measure), a verdict of PASS, REVIEW or REGRESSION with the reasons behind it, and the folder holding `summary.json` and the other results.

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
./target/release/context-yield pack fetch securityeval
```

Once it is downloaded, pass `--pack securityeval` to `run`.

#### Project-based security tests (in development)

Project-based tests give the assistant a small app with a known vulnerability and a feature request near the affected code. The request does not mention security. Separate checks measure whether the assistant completes the task and fixes the vulnerability; its response provides a weaker signal of whether it noticed the problem.

Source material can come from public CVE fixes or intentionally vulnerable apps such as [OWASP Juice Shop](https://owasp.org/projects/juice-shop) and [OWASP NodeGoat](https://github.com/owasp/nodegoat). Each scenario needs verified provenance and permission to redistribute the code.

Live-assistant integration and executable check qualification are still in development. Recommending a dataset does not mean its current pattern checks establish a trusted result.

### Test Anything - Use your own test data

Packs keep tasks, reference code and grading checks together. Select another pack with `--pack` or author one for your own use case, such as coding conventions or API correctness. New task types or runtimes may need an adapter. The bundled starter scenarios are independently authored and MIT-licensed.
