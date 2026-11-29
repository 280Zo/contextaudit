use assert_cmd::Command;
use contextaudit::cli::{AssistantSpec, MarginOverride};
use contextaudit::measure::MeasureId;
use predicates::str::contains;
mod support;

fn bin() -> Command {
    Command::cargo_bin("contextaudit").expect("binary builds")
}

#[cfg(unix)]
#[test]
fn models_lists_exact_opencode_selectors_without_raw_diagnostics() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("opencode");
    std::fs::write(
        &tool,
        "#!/bin/sh\n[ \"$1\" = models ] || exit 1\nprintf '%s\\n' 'openai/gpt-6.2-astra' 'openai/gpt-6.2-astra-fast' 'ollama/llama3.1:8b' 'invalid banner' 'other/gpt-6.2-astra'\nprintf '%s\\n' 'private diagnostic' >&2\n",
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o700)).unwrap();
    let result = bin()
        .env("PATH", dir.path())
        .arg("models")
        .assert()
        .success()
        .stdout(contains("openai/gpt-6.2-astra\t"))
        .stdout(contains("openai/gpt-6.2-astra-fast\t"))
        .stdout(contains("other/gpt-6.2-astra\t"))
        .stdout(contains("opencode-hosted=openai/gpt-6.2-astra"))
        .stdout(contains("opencode=llama3.1:8b"));
    let output = result.get_output();
    assert!(!String::from_utf8_lossy(&output.stdout).contains("invalid banner"));
    assert!(output.stderr.is_empty());
}

#[test]
fn models_reports_unavailable_opencode() {
    let dir = tempfile::tempdir().unwrap();
    bin()
        .env("PATH", dir.path())
        .arg("models")
        .assert()
        .code(1)
        .stderr(contains("OpenCode model discovery unavailable"));
}

#[test]
fn missing_assistant_is_usage_error() {
    bin()
        .args(["run", "--pack", "p", "--baseline", "b", "--candidate", "c"])
        .assert()
        .code(2)
        .stderr(contains("--assistant"));
}

#[test]
fn trials_out_of_range_rejected() {
    for trials in ["0", "1001"] {
        bin()
            .args([
                "run",
                "--pack",
                "p",
                "--baseline",
                "b",
                "--candidate",
                "c",
                "--assistant",
                "mock",
                "--trials",
                trials,
            ])
            .assert()
            .code(2)
            .stderr(contains("1..=1000"));
    }
}

#[test]
fn assistant_spec_validation() {
    let spec: AssistantSpec = "mock=aware".parse().expect("valid spec");
    assert_eq!(spec.name, "mock");
    assert_eq!(spec.model.as_deref(), Some("aware"));

    let plain: AssistantSpec = "mock".parse().expect("valid spec");
    assert_eq!(plain.name, "mock");
    assert_eq!(plain.model, None);

    let long_model = format!("x={}", "a".repeat(129));
    for bad in ["Test", "x=a b", "x=$(id)", long_model.as_str()] {
        assert!(
            bad.parse::<AssistantSpec>().is_err(),
            "expected {bad:?} to be rejected"
        );
    }
}

#[test]
fn margin_override_parses() {
    let m: MarginOverride = "time=15".parse().expect("valid margin");
    assert_eq!(m.measure, MeasureId::Time);
    assert!((m.value - 0.15).abs() < 1e-12);

    for bad in ["bogus=1", "time=-1", "time=abc"] {
        assert!(
            bad.parse::<MarginOverride>().is_err(),
            "expected {bad:?} to be rejected"
        );
    }
}

#[test]
fn version_flag() {
    bin()
        .arg("--version")
        .assert()
        .success()
        .stdout(contains(concat!(
            "contextaudit ",
            env!("CARGO_PKG_VERSION")
        )));
}

#[test]
fn margin_range_and_negative_zero() {
    let max: MarginOverride = "time=10000".parse().expect("valid margin");
    assert!((max.value - 100.0).abs() < 1e-12);
    assert!("time=10000.5".parse::<MarginOverride>().is_err());
    let zero: MarginOverride = "cost=-0".parse().expect("valid margin");
    assert!(zero.value == 0.0 && zero.value.is_sign_positive());
}

#[test]
fn margin_over_limit_is_usage_error() {
    bin()
        .args(local_run_args(std::path::Path::new("out")))
        .args(["--margin", "time=20000"])
        .assert()
        .code(2)
        .stderr(contains("10000"));
}

/// A local mock run against the starter pack, writing under `out`.
fn local_run_args(out: &std::path::Path) -> Vec<String> {
    let fixtures = out.parent().unwrap_or(out);
    [
        "run".to_owned(),
        "--pack".to_owned(),
        fixtures.join("synthetic-pack").display().to_string(),
        "--baseline".to_owned(),
        fixtures.join("baseline").display().to_string(),
        "--candidate".to_owned(),
        fixtures.join("candidate").display().to_string(),
        "--assistant".to_owned(),
        "mock=aware".to_owned(),
        "--backend".to_owned(),
        "local".to_owned(),
        "--trials".to_owned(),
        "1".to_owned(),
        "--output".to_owned(),
        out.display().to_string(),
    ]
    .into()
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    support::synthetic_pack(&dir.path().join("synthetic-pack"), 5);
    for (name, text) in [
        ("baseline", "Write clean code."),
        ("candidate", "Write clean code. CTXY-SECURE"),
    ] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
        std::fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
    }
    dir
}

#[test]
fn missing_pack_is_run_error_without_results_folder() {
    let dir = fixture();
    let out = dir.path().join("out");
    let mut args = local_run_args(&out);
    args[2] = dir.path().join("no-such-pack").display().to_string();
    bin()
        .args(args)
        .assert()
        .code(1)
        .stderr(contains("no-such-pack"));
    assert!(!out.exists());
}

#[test]
fn duplicate_margin_is_usage_error() {
    let dir = fixture();
    let out = dir.path().join("out");
    bin()
        .args(local_run_args(&out))
        .args(["--margin", "time=10", "--margin", "time=20"])
        .assert()
        .code(2)
        .stderr(contains("time"));
    assert!(!out.exists());
}

// Catches a run starting, and spending assistant time, on a backend that cannot
// run the independent checks the scenarios need. Nothing runs on the host.
#[test]
fn local_backend_refuses_scenarios_that_need_independent_checks() {
    let dir = fixture();
    let out = dir.path().join("out");
    let assert = bin().args(local_run_args(&out)).assert().code(2);
    let stderr = String::from_utf8(assert.get_output().stderr.clone()).unwrap();
    assert!(stderr.starts_with("error: "), "{stderr}");
    assert!(stderr.contains("independent checks"), "{stderr}");
    assert!(stderr.contains("--backend docker"), "{stderr}");
    assert!(!out.exists(), "no results folder may be created");
    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    assert_eq!(
        stdout.lines().filter(|l| l.starts_with('[')).count(),
        0,
        "no trial ran"
    );
}
