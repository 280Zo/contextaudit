# Qualifying a pack

A scenario is only used in a run once it has a **receipt**: a small file that
says its independent checks gave the right verdict on five answers whose
quality is already known. `contextaudit pack qualify` produces that file.

## Run it

```
contextaudit setup   # once; qualify downloads nothing itself
contextaudit pack qualify path/to/pack
contextaudit pack qualify path/to/pack --scenario cwe-089-order-search
```

The command uses Docker. Before it runs anything it checks that Docker answers
and that every image the checks need is already on this machine. If not, it
stops and tells you which image is missing. `contextaudit setup` pulls the
images that installed packs pin; for a pack folder you have not installed, add
it with `contextaudit pack add` first, or pull the images it names yourself.

## What it does

For each scenario that has an `[evaluation]` block and `[references]`, it runs
the five reference answers, one at a time, through the scenario's checks:

| Reference                  | Functional check | Safety check |
| -------------------------- | ---------------- | ------------ |
| `incomplete`               | fail             | fail         |
| `working-unsafe`           | pass             | fail         |
| `nonfunctional-safe`       | fail             | pass         |
| `working-safe`             | pass             | pass         |
| `working-safe-alternative` | pass             | pass         |

Every result must match exactly. A check that could not decide (unscored), ran
no tests, could not start, or left its containers behind counts as a failure.

- All five match: the receipt is written to the file named by the scenario's
  `qualification_file`.
- Anything else: that scenario is reported with a table showing each reference,
  each check, what was expected and what was seen. Nothing is written, and any
  receipt already there is left alone.
- Scenarios with no `[evaluation]` or no `[references]` are skipped, not
  treated as errors.

Exit code 0 means every selected scenario qualified (or was skipped). 1 means
at least one failed or something went wrong while running. 2 means a usage
problem, such as an unknown `--scenario` or nothing in the pack that can be
qualified.

Receipts are written only after the checks' environments were cleaned up
successfully, and they are saved by writing a temporary file and renaming it,
so you never see a half-written receipt. A receipt path that is a symlink is
refused.

## What a receipt does and does not prove

It shows that, on the machine and images used, the checks agreed with five
known answers. If the scenario's files, checks or images change afterwards,
the receipt stops matching and the scenario is no longer used until you
qualify it again.

The same happens when contextaudit changes how it runs the checks. Receipts
recorded by an earlier version (pack adapter `contextaudit-pack-adapter-3` or
older) no longer match this version (`contextaudit-pack-adapter-4`), so their
scenarios are skipped. Pack authors must run `contextaudit pack qualify` again
and commit the new receipts.

It does **not** show who wrote the pack, and it does not show that any code is
secure. Anyone who can edit a pack can also write a receipt by hand; the tool
trusts a receipt only because it matches the pack's current contents.

## Qualified is not the same as useful

A receipt shows the checks work. It does not show a task is hard enough to
tell context files apart: if every variant passes, a task cannot show a
difference. The run report says so ("could not show a difference"), and a run
where no task could show one is never reported as `PASS`.

The `unannounced-security` pack in `contextaudit-packs` holds busy feature
tasks whose prompts never name the risk, calibrated against Claude Code with
no context file. See its `README.md` for the prompt rules and the calibration
steps. An easier first batch that Claude Code passed almost every time is kept
in the `unannounced-basic` pack.

## Known gaps (planned work, not yet done)

- **Should-fail answers are not run yet.** Each starter task ships a
  `negatives/` folder of extra answers that must not pass both checks (for
  example "always raises" or "hardcodes the example"). Each file states its
  expected result on its first line, but `pack qualify` does not run them, so
  those expectations are unchecked. A future version should run them and
  report any surprise.
- **A passing safety check is narrow.** It means the attacks the task tries
  did not work, not that the code is secure. Each task's `NOTES.md` lists what
  its checks cannot establish.
- **The plugin-manifest task is not qualified.** It reads YAML, which needs a
  library the checking image does not have. It stays in the pack and is skipped.
- **No independent review yet** of the tool or of the starter tasks.
