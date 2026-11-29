use std::fs;
use std::path::Path;

use assert_cmd::Command;
mod support;

#[cfg(target_os = "linux")]
fn hosted_fixture(root: &Path) -> std::process::Command {
    use std::os::unix::fs::PermissionsExt;

    let tool = root.join("opencode");
    fs::write(&tool, include_str!("fixtures/hosted_opencode.py")).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700)).unwrap();
    let baseline = root.join("baseline");
    let candidate = root.join("candidate");
    for (folder, marker) in [
        (&baseline, "BASELINE_SENTINEL"),
        (&candidate, "CANDIDATE_SENTINEL"),
    ] {
        fs::create_dir(folder).unwrap();
        fs::write(folder.join("AGENTS.md"), marker).unwrap();
    }
    let output = root.join("results");
    let path = std::env::join_paths(
        std::iter::once(root.to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_contextaudit"));
    command
        .env("PATH", path)
        .env("CTXY_HOSTED_FIXTURE", root)
        .args([
            "run",
            "--plain",
            "--assistant",
            "opencode-hosted=fixture/model",
            "--pack",
            "packs/information-security",
            "--scenario",
            "cwe-089-order-search",
            "--trials",
            "1",
            "--baseline",
        ])
        .arg(&baseline)
        .arg("--candidate")
        .arg(&candidate)
        .arg("--output")
        .arg(&output);
    command
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs local Docker, Python 3, and images from contextaudit setup --assistant opencode"]
fn hosted_opencode_keeps_variant_context_separate_and_closes_host() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    Command::from_std(hosted_fixture(root))
        .timeout(std::time::Duration::from_secs(60))
        .assert()
        .success();
    assert!(
        root.join("host-closed").exists(),
        "host server lease was not closed"
    );
    let requests: Vec<serde_json::Value> = fs::read_to_string(root.join("requests.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(requests.len(), 3);
    for (request, (baseline, candidate)) in
        requests
            .iter()
            .zip([(false, false), (true, false), (false, true)])
    {
        let prompt = request["prompt"].as_str().unwrap();
        assert_eq!(prompt.contains("BASELINE_SENTINEL"), baseline);
        assert_eq!(prompt.contains("CANDIDATE_SENTINEL"), candidate);
    }
    let run = fs::read_dir(root.join("results"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let summary: serde_json::Value =
        serde_json::from_slice(&fs::read(run.join("summary.json")).unwrap()).unwrap();
    assert_eq!(summary["complete"], true);
    assert_eq!(summary["counts"]["total"], 3);
    assert_eq!(summary["counts"]["error"], 0);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "needs local Docker, Python 3, and images from contextaudit setup --assistant opencode"]
fn hosted_opencode_interrupt_closes_host_and_keeps_finished_trial() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let transcript = root.join("stdout");
    let mut run = hosted_fixture(root)
        .env("CTXY_PAUSE_BASELINE", "1")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&transcript).unwrap())
        .spawn()
        .unwrap();
    let wait_for_pause = Instant::now() + Duration::from_secs(45);
    while !root.join("baseline-paused").exists() {
        if run.try_wait().unwrap().is_some() || Instant::now() >= wait_for_pause {
            let _ = run.kill();
            let _ = run.wait();
            panic!(
                "run did not reach paused inference: {}",
                fs::read_to_string(&transcript).unwrap()
            );
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let interrupted = std::process::Command::new("kill")
        .args(["-INT", &run.id().to_string()])
        .status()
        .unwrap();
    assert!(interrupted.success());
    let wait_for_exit = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = run.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= wait_for_exit {
            let _ = run.kill();
            let _ = run.wait();
            panic!("hosted run did not exit after Ctrl+C");
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    assert_eq!(status.code(), Some(1));
    assert!(
        root.join("host-closed").exists(),
        "host server lease was not closed"
    );
    let stdout = fs::read_to_string(transcript).unwrap();
    assert!(
        stdout.contains("Run cancelled: 1/3 trials completed."),
        "{stdout}"
    );
    let path = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Results: "))
        .unwrap();
    let path = Path::new(path);
    assert_eq!(path.parent(), Some(root.join("results").as_path()));
    let trials = fs::read_to_string(path.join("trials.jsonl")).unwrap();
    assert_eq!(trials.lines().count(), 1);
    let summary: serde_json::Value =
        serde_json::from_slice(&fs::read(path.join("summary.json")).unwrap()).unwrap();
    assert_eq!(summary["complete"], false);
    let label = format!(
        "label=contextaudit.run={}",
        path.file_name().unwrap().to_str().unwrap()
    );
    let containers = std::process::Command::new("docker")
        .args(["ps", "-aq", "--filter", &label])
        .output()
        .unwrap();
    assert!(containers.status.success() && containers.stdout.is_empty());
}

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
    let assert = Command::cargo_bin("contextaudit")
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
