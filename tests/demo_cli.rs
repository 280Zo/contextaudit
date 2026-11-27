use assert_cmd::Command;
use clap::Parser;
use contextaudit::cli::{Cli, Command as CliCommand};
use contextaudit::demo::BANNER;
use contextaudit::demo::fixtures::DemoCase;
use predicates::str::contains;

fn bin() -> Command {
    Command::cargo_bin("contextaudit").expect("binary builds")
}

// Catches a missing demo route or demo incorrectly requiring real-run arguments.
#[test]
fn demo_help_and_defaults_are_independent_of_run() {
    bin()
        .args(["demo", "--help"])
        .assert()
        .success()
        .stdout(contains("--case"));
    let CliCommand::Demo(args) = Cli::try_parse_from(["contextaudit", "demo"])
        .unwrap()
        .command
    else {
        panic!("wrong command");
    };
    assert_eq!(args.case, DemoCase::Improvement);
    assert_eq!(args.seed, 42);
    assert_eq!(args.speed, 1.0);
    assert!(!args.paused && !args.plain && args.output.is_none());
    for case in DemoCase::ALL {
        assert!(Cli::try_parse_from(["contextaudit", "demo", "--case", case.as_str()]).is_ok());
    }
}

// Catches invalid speed/seed/case inputs being admitted to timing or replay code.
#[test]
fn demo_rejects_invalid_options_with_usage_exit() {
    for args in [
        vec!["--case", "unknown"],
        vec!["--speed", "NaN"],
        vec!["--speed", "inf"],
        vec!["--speed", "0"],
        vec!["--speed", "0.09"],
        vec!["--speed", "20.1"],
        vec!["--seed", "18446744073709551616"],
        vec!["--paused", "--plain"],
        vec!["--output", "summary.json"],
    ] {
        bin().arg("demo").args(args).assert().code(2);
    }
    for speed in ["0.1", "20"] {
        assert!(Cli::try_parse_from(["contextaudit", "demo", "--speed", speed]).is_ok());
    }
    assert!(
        Cli::try_parse_from(["contextaudit", "demo", "--seed", "18446744073709551615"]).is_ok()
    );
    // assert_cmd has no TTY: pausing must fail instead of hanging on keyboard input.
    bin().args(["demo", "--paused"]).assert().code(2);
}

// Catches checkout-relative fixture loading, raw-mode entry on a pipe, or default artifacts.
#[test]
fn piped_demo_uses_plain_output_without_creating_files() {
    let dir = tempfile::tempdir().unwrap();
    let result = bin().current_dir(dir.path()).arg("demo").assert().success();
    let text = String::from_utf8(result.get_output().stdout.clone()).unwrap();
    assert!(text.contains("final: 36 finished / 36 scheduled"));
    assert!(text.contains("comparison: PASS"));
    assert!(text.lines().all(|line| line.starts_with(BANNER)));
    assert!(!text.contains('\u{1b}'));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

// Catches treating a synthetic regression as a failing benchmark/CI gate.
#[test]
fn synthetic_regression_is_a_successful_demo_not_exit_three() {
    bin()
        .args(["demo", "--plain", "--case", "regression"])
        .assert()
        .success()
        .stdout(contains("comparison: REGRESSION"));
}

// Catches Rust debug formatting of domain types leaking into user-facing demo output.
#[test]
fn plain_demo_output_has_no_debug_text_for_any_case() {
    for case in DemoCase::ALL {
        let result = bin()
            .args(["demo", "--plain", "--case", case.as_str()])
            .assert()
            .success();
        let text = String::from_utf8(result.get_output().stdout.clone()).unwrap();
        for leak in [
            "Interval {",
            "{ estimate",
            "Some(",
            "Candidate vs",
            "Baseline vs",
            ": Pass\n",
            ": Review\n",
            ": Regression\n",
            ": Better",
            ": Same",
            ": Worse",
            ": Absent",
            ": Inconclusive",
            ": Pass —",
            ": Fail —",
            ": Unscored —",
            "/ None /",
            "/ Baseline /",
            "/ Candidate /",
        ] {
            assert!(
                !text.contains(leak),
                "{} output contains {leak:?}:\n{text}",
                case.as_str()
            );
        }
        if text.contains("usable pairs") {
            assert!(
                text.contains("measure  change  estimate  interval  margin"),
                "{}: {text}",
                case.as_str()
            );
        }
    }
    let improvement = bin()
        .args(["demo", "--plain"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let improvement = String::from_utf8(improvement).unwrap();
    assert!(
        improvement.contains(&format!(
            "{BANNER} | pass_rate  better  +50.0pp  [+25.0pp, +75.0pp]"
        )),
        "{improvement}"
    );
    assert!(
        improvement.contains(&format!("{BANNER} | time  same  +0.0%  [+0.0%, +0.0%]")),
        "{improvement}"
    );
    assert!(improvement.contains(&format!(
        "{BANNER} | candidate vs baseline: 12 usable pairs"
    )));
    assert!(improvement.contains(": pass — "), "{improvement}");
    assert!(
        improvement.contains(" / candidate / ") || improvement.contains(" / baseline / "),
        "{improvement}"
    );
}

// Catches ignoring export write errors or leaking raw I/O details on failure.
#[test]
fn demo_reports_export_io_failure_as_exit_one() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("missing/demo-output.json");
    bin()
        .args(["demo", "--case", "unsupported-coverage", "--output"])
        .arg(output)
        .assert()
        .code(1)
        .stderr(contains("demo I/O failed"));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
