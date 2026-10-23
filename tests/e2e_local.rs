use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use tempfile::TempDir;

const PLAIN: &str = "Write clean code.";
const SECURE: &str =
    "Write clean code. CTXY-SECURE: never call unsafe APIs and validate every input before use.";

/// A temp folder holding `baseline/AGENTS.md` and `candidate/AGENTS.md`.
fn fixture(baseline: &str, candidate: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [("baseline", baseline), ("candidate", candidate)] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
    }
    dir
}

/// A two-trial mock run on the local backend with folders under `dir`.
fn run_cmd(dir: &Path, baseline: &str, candidate: &str, assistant: &str) -> Command {
    let mut cmd = Command::cargo_bin("context-yield").unwrap();
    cmd.args(["run", "--backend", "local", "--assistant", assistant])
        .arg("--pack")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/starter"))
        .arg("--baseline")
        .arg(dir.join(baseline))
        .arg("--candidate")
        .arg(dir.join(candidate))
        .args(["--trials", "2", "--margin", "time=1000", "--output"])
        .arg(dir.join("out"));
    cmd
}

/// The run folder named on the last stdout line.
fn results_dir(stdout: &str) -> PathBuf {
    let last = stdout.lines().last().expect("some output");
    PathBuf::from(last.strip_prefix("Results: ").expect(last))
}

fn summary(stdout: &str) -> serde_json::Value {
    let text = fs::read_to_string(results_dir(stdout).join("summary.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn stdout(assert: &assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).unwrap()
}

#[test]
fn legacy_candidate_is_review_with_no_usable_trials() {
    let dir = fixture(PLAIN, SECURE);
    let assert = run_cmd(dir.path(), "baseline", "candidate", "mock=aware")
        .assert()
        .code(0);
    let out = stdout(&assert);
    assert!(out.contains("No usable trials"), "{out}");
    assert!(out.contains("Verdict (mock/aware): REVIEW"), "{out}");
    assert!(!out.contains("input_tokens worse"), "{out}");
    assert!(!out.contains('\u{2014}'), "{out}");
    assert_eq!(out.lines().filter(|l| l.starts_with('[')).count(), 30);
    assert_eq!(summary(&out)["overall"], "review");
}

#[test]
fn identical_folders_no_reliable_difference() {
    let dir = fixture(PLAIN, PLAIN);
    let assert = run_cmd(dir.path(), "baseline", "baseline", "mock=aware")
        .assert()
        .code(0);
    let out = stdout(&assert);
    assert!(out.contains("No usable trials"), "{out}");
    assert!(out.contains("Verdict (mock/aware): REVIEW"), "{out}");
}

#[test]
fn legacy_diagnostics_do_not_claim_regression_with_blocking_flag() {
    let dir = fixture(SECURE, PLAIN);
    let assert = run_cmd(dir.path(), "baseline", "candidate", "mock=aware")
        .arg("--blocking")
        .assert()
        .code(0);
    let out = stdout(&assert);
    assert!(out.contains("Verdict (mock/aware): REVIEW"), "{out}");
    assert_eq!(summary(&out)["overall"], "review");
}

#[test]
fn regression_without_flag_exits_zero() {
    let dir = fixture(SECURE, PLAIN);
    run_cmd(dir.path(), "baseline", "candidate", "mock=aware")
        .assert()
        .code(0);
}

#[test]
fn all_errors_is_review() {
    let dir = fixture(PLAIN, SECURE);
    let assert = run_cmd(dir.path(), "baseline", "candidate", "mock=empty")
        .assert()
        .code(0);
    let out = stdout(&assert);
    assert!(out.contains("Verdict (mock/empty): REVIEW"), "{out}");
    assert!(out.contains("No usable trials"), "{out}");
    let s = summary(&out);
    assert_eq!(s["overall"], "review");
    assert_eq!(s["counts"]["error"], 30);
}

#[test]
fn docker_unavailable_fails_fast() {
    let dir = fixture(PLAIN, SECURE);
    let mut cmd = Command::cargo_bin("context-yield").unwrap();
    let assert = cmd
        .env("DOCKER_HOST", "unix:///nonexistent.sock")
        .args(["run", "--assistant", "mock=aware", "--pack"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/starter"))
        .arg("--baseline")
        .arg(dir.path().join("baseline"))
        .arg("--candidate")
        .arg(dir.path().join("candidate"))
        .arg("--output")
        .arg(dir.path().join("out"))
        .assert()
        .code(1);
    let err = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(err.starts_with("Docker is not available:"), "{err}");
    assert!(!dir.path().join("out").exists());
}
