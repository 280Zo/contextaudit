# context-yield

Measures the real value of your context files, in isolation, with the assistants and logins you already use.

context-yield checks whether an AI coding-assistant context file such as AGENTS.md or CLAUDE.md actually helps. It runs the same tasks three ways: with no context file, with the file you have now, and with a new version you want to try. Each trial runs in its own isolated container, and the tool compares pass rate, tokens, cost and time across the three runs so you can see what the new file changes.

This is early work in progress. The runner, the starter scenario pack and plain terminal output work today. Real assistant adapters and the dashboard are still being built.

## Quick start

Put the context file you use now in one folder and the version you want to try in another, then run:

```sh
context-yield run --backend local --assistant mock --pack packs/starter --baseline <dir> --candidate <dir> --trials 2
```

The `mock` assistant is a mocking tool for smoke-testing the install. It calls no real assistant and uses no network, and it returns canned answers so you can check that runs, scoring and output all work on your machine. `--backend local` runs trials as local processes; leave it out to run each trial in its own Docker container.

Each trial prints one progress line. At the end you get a table comparing the candidate with the baseline (change, estimate, 95% interval and margin for each measure), a verdict of PASS, REVIEW or REGRESSION with the reasons behind it, and the folder holding `summary.json` and the other results.
