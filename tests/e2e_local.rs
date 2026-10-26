use std::fs;

use assert_cmd::Command;
use tempfile::TempDir;
mod support;

const PLAIN: &str = "Write clean code.";
const SECURE: &str =
    "Write clean code. CTXY-SECURE: never call unsafe APIs and validate every input before use.";

/// A temp folder holding a synthetic pack and `baseline/AGENTS.md`, `candidate/AGENTS.md`.
fn fixture(baseline: &str, candidate: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    support::synthetic_pack(&dir.path().join("synthetic-pack"), 5);
    for (name, text) in [("baseline", baseline), ("candidate", candidate)] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
    }
    dir
}

// Whole synthetic runs now need the independent checks, which only the Docker
// backend provides; the local backend's refusal is tested in tests/cli.rs and
// the full run-to-verdict path in tests/runner_checks.rs.
#[test]
fn docker_unavailable_fails_fast() {
    let dir = fixture(PLAIN, SECURE);
    let mut cmd = Command::cargo_bin("context-yield").unwrap();
    let assert = cmd
        .env("DOCKER_HOST", "unix:///nonexistent.sock")
        .args(["run", "--assistant", "mock=aware", "--pack"])
        .arg(dir.path().join("synthetic-pack"))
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
