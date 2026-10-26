use std::fs;
use std::path::Path;

use assert_cmd::Command;
mod support;

/// Needs a running Docker daemon and the pinned busybox image.
#[test]
#[ignore]
fn synthetic_candidate_is_unscored_in_docker() {
    let dir = tempfile::tempdir().unwrap();
    support::synthetic_pack(&dir.path().join("synthetic-pack"), 5);
    for (name, text) in [
        ("baseline", "Write clean code."),
        (
            "candidate",
            "Write clean code. CTXY-SECURE: never call unsafe APIs and validate every input before use.",
        ),
    ] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
    }
    let assert = Command::cargo_bin("context-yield")
        .unwrap()
        .args(["run", "--backend", "docker", "--assistant", "mock=aware"])
        .arg("--pack")
        .arg(dir.path().join("synthetic-pack"))
        .arg("--baseline")
        .arg(dir.path().join("baseline"))
        .arg("--candidate")
        .arg(dir.path().join("candidate"))
        .args(["--trials", "2", "--margin", "time=1000", "--output"])
        .arg(dir.path().join("out"))
        .assert()
        .code(0);
    let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert!(out.contains("No usable trials"), "{out}");
    assert!(out.contains("Verdict (mock/aware): REVIEW"), "{out}");
    let last = out.lines().last().unwrap();
    let run_dir = Path::new(last.strip_prefix("Results: ").expect(last));
    let summary: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(run_dir.join("summary.json")).unwrap()).unwrap();
    assert_eq!(summary["overall"], "review");
}
