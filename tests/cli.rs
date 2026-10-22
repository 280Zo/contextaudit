use assert_cmd::Command;
use context_yield::cli::{AssistantSpec, MarginOverride};
use context_yield::measure::MeasureId;
use predicates::str::contains;

fn bin() -> Command {
    Command::cargo_bin("context-yield").expect("binary builds")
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
        .stdout(contains("context-yield 0.1.0"));
}

#[test]
fn valid_run_exits_run_error_until_runner_exists() {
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
            "mock=aware",
            "--margin",
            "pass_rate=2",
        ])
        .assert()
        .code(1);
}
