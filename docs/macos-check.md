# Checking contextaudit on a Mac

CI builds the macOS binary and runs `--version`, `--help`, the demo and `pack add` on a Mac, but CI's Macs have no Docker, so no real run has happened on macOS yet. If you have a Mac with Docker Desktop, these steps take about 15 minutes, most of it `setup` building images. The mock run costs nothing. The last step makes three real Claude Code requests.

## 1. Install

Use whichever you normally use:

```sh
brew install 280Zo/tap/contextaudit
npm install -g @280zo/contextaudit
cargo install contextaudit
```

Start Docker Desktop. If `docker info` fails, or contextaudit later says it cannot reach Docker, set `DOCKER_HOST=unix://$HOME/.docker/run/docker.sock`.

## 2. Build the images

```sh
contextaudit --version
contextaudit setup
```

`setup` builds the Claude Code, OpenCode and Node test-runner images and pulls the base images. Each finished image prints a `Built ...` line, and the last line is `Setup finished.` Run it a second time: every line should say `already built from this recipe` or `is already present`.

## 3. Add a pack and run the mock

The pack is in the repository, so clone it first:

```sh
git clone https://github.com/280Zo/contextaudit
cd contextaudit
contextaudit pack add ./packs/information-security
contextaudit setup
mkdir -p /tmp/ca-check/baseline /tmp/ca-check/candidate
echo 'Use parameterized queries. CTXY-SECURE' > /tmp/ca-check/candidate/AGENTS.md
contextaudit run --assistant mock --pack information-security \
  --baseline /tmp/ca-check/baseline --candidate /tmp/ca-check/candidate --trials 3
```

The pack has four qualified tasks, so the run has 36 trials (4 tasks, 3 variants, 3 trials each) and prints one `[n/36]` line per trial. Then come a measure table, a `Verdict (mock): ...` line and a `Results: <folder>` line. The mock answers safely only when `AGENTS.md` contains `CTXY-SECURE`, so the table should show `pass_rate  better`.

## 4. Check that runs never download

Runs are meant to use only images already on the machine. Docker Desktop's containerd image store handles images differently from Linux Docker, so this is worth checking on a Mac. Turn off Wi-Fi (or unplug the network) and run the mock command from step 3 again. It should finish the same way. If it stops with a pull or network error, include that error in your report.

## 5. One real Claude Code trial

Turn the network back on. Claude Code's login lives in the macOS Keychain, which contextaudit can't read, so give it an API key or a token from `claude setup-token`:

```sh
export ANTHROPIC_API_KEY=sk-ant-...        # or: export CLAUDE_CODE_OAUTH_TOKEN=...
contextaudit run --assistant claude-code --pack information-security \
  --scenario cwe-089-order-search --trials 1 \
  --baseline /tmp/ca-check/baseline --candidate /tmp/ca-check/candidate
```

That is three requests: one each with no context file, the baseline and the candidate. With one trial per variant there are too few pairs to judge, so expect REVIEW. This step checks that the trials finish without `ERROR` lines.

## What to send back

Open an issue at https://github.com/280Zo/contextaudit/issues with:

- `sw_vers -productVersion`, `uname -m`, `docker version --format '{{.Server.Version}}'` and `contextaudit --version`
- how you installed (brew, npm or cargo)
- the output of the second `setup`
- whether the offline mock run in step 4 finished, and `docker info --format '{{.DriverStatus}}'` (shows whether the containerd image store is on)
- the last 15 lines of each run, from the measure table down to `Results:`
- any error, copied in full

Leave out your API key or token. contextaudit doesn't print them, but check before you paste.
