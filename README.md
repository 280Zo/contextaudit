# context-yield

Measures the real value of your context files, in isolation, with the assistants and logins you already use.

context-yield checks whether an AI coding-assistant context file such as AGENTS.md or CLAUDE.md actually helps. It runs the same tasks three ways: with no context file, with the file you have now, and with a new version you want to try. Each trial runs in its own isolated container, and the tool compares pass rate, tokens, cost and time across the three runs so you can see what the new file changes.

This is early work in progress. The command-line interface exists, but the runner, scenario packs and reports are still being built, so `context-yield run` currently checks its arguments and then stops.
