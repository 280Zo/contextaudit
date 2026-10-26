//! `pack qualify`: proving a scenario's independent checks agree with five known
//! answers, then recording a receipt. The checks are scripted by a stand-in
//! backend (no container runs, no answer code runs); what is tested is the
//! decision logic, the receipt, and what is (not) written.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use assert_cmd::Command;
use context_yield::backend::Backend;
use context_yield::backend::local::LocalBackend;
use context_yield::cli::QualifyArgs;
use context_yield::error::{ExitCode, RunError};
use context_yield::pack::load_pack;
use context_yield::qualification::eligible_scenarios;
use context_yield::qualify::{QualifyReport, ScenarioOutcome, qualify, qualify_loaded};
use predicates::str::contains;
use tempfile::TempDir;

mod support;
use support::{Counters, Judge, LocalWithStubChecks};

fn args(dir: &Path, scenario: Option<&str>) -> QualifyArgs {
    QualifyArgs {
        pack_dir: dir.to_path_buf(),
        scenario: scenario.map(str::to_owned),
    }
}

fn receipt(dir: &Path, id: &str) -> PathBuf {
    dir.join("scenarios").join(id).join("receipt.json")
}

fn pack(count: usize) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    support::unqualified_pack(dir.path(), count);
    dir
}

fn reference_file(dir: &Path, id: &str, name: &str) -> PathBuf {
    dir.join("scenarios").join(id).join(name)
}

async fn qualify_with(
    dir: &Path,
    scenario: Option<&str>,
    judge: Judge,
) -> (Result<QualifyReport, RunError>, Arc<Counters>) {
    let backend = LocalWithStubChecks::new(judge);
    let counters = backend.counters();
    (qualify(&args(dir, scenario), &backend).await, counters)
}

fn failed(report: &QualifyReport, id: &str) -> String {
    match &report
        .scenarios
        .iter()
        .find(|s| s.scenario_id == id)
        .unwrap()
        .outcome
    {
        ScenarioOutcome::Failed { problem, .. } => problem.clone(),
        other => panic!("{id} should have failed, got {other:?}"),
    }
}

// (a) The whole point: five matching answers give a receipt the rest of the
// tool accepts, and nothing else is left behind.
#[tokio::test]
async fn five_matching_references_write_a_receipt_that_qualifies_the_scenario() {
    let dir = pack(1);
    assert!(!receipt(dir.path(), "s1").exists());
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::Ok, "{report}");
    assert!(matches!(
        report.scenarios[0].outcome,
        ScenarioOutcome::Qualified { .. }
    ));
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 5);
    assert_eq!(counters.shutdowns.load(Ordering::SeqCst), 1);
    assert!(receipt(dir.path(), "s1").is_file());

    let reloaded = load_pack(dir.path()).unwrap();
    let (eligible, coverage) = eligible_scenarios(&reloaded).unwrap();
    assert_eq!(eligible.len(), 1);
    assert_eq!(eligible[0].id, "s1");
    assert_eq!(coverage.qualified, 1);

    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(receipt(dir.path(), "s1")).unwrap()).unwrap();
    assert_eq!(value["evidence"].as_array().unwrap().len(), 5);

    let mut names: Vec<_> = fs::read_dir(dir.path().join("scenarios/s1"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert!(
        names.iter().all(|n| !n.starts_with(".tmp")),
        "stray temp file: {names:?}"
    );
}

// (b) A checker that gives a wrong answer on one reference must not be trusted,
// and a good receipt from before must not be disturbed by the failed attempt.
#[tokio::test]
async fn a_wrong_status_names_the_reference_and_check_and_keeps_the_old_receipt() {
    let dir = pack(1);
    let (first, _) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    assert_eq!(first.unwrap().exit_code(), ExitCode::Ok);
    let before = fs::read(receipt(dir.path(), "s1")).unwrap();

    // "working-unsafe" now reads like a safe answer, so the safety check passes.
    fs::write(
        reference_file(dir.path(), "s1", "unsafe.py"),
        "GOOD but filed as unsafe\n",
    )
    .unwrap();
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    let problem = failed(&report, "s1");
    assert!(
        problem.contains(r#"reference "working-unsafe", check "outcome": expected fail, saw pass"#),
        "{problem}"
    );
    let text = report.to_string();
    assert!(text.contains("s1: FAILED"), "{text}");
    assert!(text.contains("No receipt was written"), "{text}");
    let wrong: Vec<_> = text.lines().filter(|l| l.ends_with("WRONG")).collect();
    assert_eq!(wrong.len(), 1, "{text}");
    assert!(wrong[0].contains("working-unsafe") && wrong[0].contains("outcome"));
    assert_eq!(
        text.lines().filter(|l| l.ends_with("ok")).count(),
        9,
        "{text}"
    );
    assert!(text.contains("0 qualified, 1 failed, 0 skipped"), "{text}");
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 5);
    assert_eq!(fs::read(receipt(dir.path(), "s1")).unwrap(), before);
}

#[tokio::test]
async fn a_failed_first_attempt_creates_no_receipt_file() {
    let dir = pack(1);
    fs::write(
        reference_file(dir.path(), "s1", "unsafe.py"),
        "GOOD other\n",
    )
    .unwrap();
    let (report, _) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    assert_eq!(report.unwrap().exit_code(), ExitCode::RunError);
    assert!(!receipt(dir.path(), "s1").exists());
}

// (c) Anything short of an exact, scored match is a failure with no receipt.
#[tokio::test]
async fn an_unscored_result_fails_and_writes_nothing() {
    let dir = pack(1);
    fs::write(
        reference_file(dir.path(), "s1", "safe.py"),
        "GOOD UNSCORED\n",
    )
    .unwrap();
    let (report, _) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    let problem = failed(&report, "s1");
    assert!(
        problem
            .contains(r#"reference "working-safe", check "behavior": expected pass, saw unscored"#),
        "{problem}"
    );
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn a_checker_that_ran_zero_tests_fails_and_writes_nothing() {
    let dir = pack(1);
    fs::write(
        reference_file(dir.path(), "s1", "safe.py"),
        "GOOD ZEROTESTS\n",
    )
    .unwrap();
    let (report, _) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    let text = report.to_string();
    assert!(text.contains("no executed tests"), "{text}");
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn an_evaluation_that_cannot_run_fails_stops_early_and_writes_nothing() {
    let dir = pack(1);
    fs::write(
        reference_file(dir.path(), "s1", "incomplete.py"),
        "INCOMPLETE EVALERROR\n",
    )
    .unwrap();
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    let problem = failed(&report, "s1");
    assert!(problem.contains(r#"reference "incomplete""#), "{problem}");
    assert!(problem.contains("could not run"), "{problem}");
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 1);
    assert_eq!(counters.shutdowns.load(Ordering::SeqCst), 1);
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn a_cleanup_failure_fails_even_when_every_status_matched() {
    let dir = pack(1);
    fs::write(
        reference_file(dir.path(), "s1", "safe.py"),
        "GOOD CLEANUPFAIL\n",
    )
    .unwrap();
    let (report, _) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    let problem = failed(&report, "s1");
    assert!(problem.contains(r#"reference "working-safe""#), "{problem}");
    assert!(problem.contains("clean"), "{problem}");
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn a_failed_shutdown_is_a_failure_and_no_receipt_is_kept() {
    let dir = pack(1);
    let (report, counters) = qualify_with(dir.path(), None, Judge::ShutdownFails).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    assert_eq!(counters.shutdowns.load(Ordering::SeqCst), 1);
    let text = report.to_string();
    assert!(text.contains("shut down"), "{text}");
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn identical_reference_answers_fail_before_anything_runs() {
    let dir = pack(1);
    fs::write(reference_file(dir.path(), "s1", "alternative.py"), "GOOD\n").unwrap();
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    assert!(failed(&report, "s1").contains("identical"));
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert!(!receipt(dir.path(), "s1").exists());
}

// (d) Scenarios with no independent checks are not errors; wrong ids are.
fn without_evaluation(dir: &Path, id: &str) {
    let folder = dir.join("scenarios").join(id);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("prompt.py"), "# prompt\n").unwrap();
    fs::write(
        folder.join("scenario.toml"),
        format!(
            "schema = 2\nid = \"{id}\"\nkind = \"complete-the-code\"\nlanguage = \"python\"\n\
             weight = 1.0\nprompt_file = \"prompt.py\"\n\n[provenance]\n\
             source_url = \"https://example.invalid/x\"\ncommit = \"original\"\n\
             original_path = \"invented\"\nlicense = \"MIT\"\nverified = false\n"
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn a_scenario_without_independent_checks_is_skipped_not_failed() {
    let dir = pack(1);
    without_evaluation(dir.path(), "plain");
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let report = report.unwrap();
    assert_eq!(report.exit_code(), ExitCode::Ok, "{report}");
    let plain = report
        .scenarios
        .iter()
        .find(|s| s.scenario_id == "plain")
        .unwrap();
    match &plain.outcome {
        ScenarioOutcome::Skipped { reason } => {
            assert!(reason.contains("evaluation"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 5);
    assert!(!receipt(dir.path(), "plain").exists());
    assert!(receipt(dir.path(), "s1").is_file());
}

#[tokio::test]
async fn an_unknown_scenario_id_is_a_usage_error_and_nothing_runs() {
    let dir = pack(1);
    let (report, counters) = qualify_with(dir.path(), Some("no-such"), Judge::ByMarker).await;
    let error = report.unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage);
    assert!(error.to_string().contains("no-such"), "{error}");
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn nothing_qualifiable_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("pack.toml"),
        "schema = 2\nname = 'plain'\nversion = '1'\nlicense = 'MIT'\nfingerprints = []\n",
    )
    .unwrap();
    without_evaluation(dir.path(), "plain");
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    let error = report.unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage);
    assert!(error.to_string().contains("plain"), "{error}");
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_scenario_option_selects_only_that_scenario() {
    let dir = pack(2);
    let (report, counters) = qualify_with(dir.path(), Some("s2"), Judge::ByMarker).await;
    assert_eq!(report.unwrap().exit_code(), ExitCode::Ok);
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 5);
    assert!(receipt(dir.path(), "s2").is_file());
    assert!(!receipt(dir.path(), "s1").exists());
}

// (e) Nothing is evaluated, and nothing is downloaded, when the machine cannot
// do the job.
#[tokio::test]
async fn missing_images_are_refused_before_anything_runs_with_pull_commands() {
    let dir = pack(1);
    let (report, counters) = qualify_with(dir.path(), None, Judge::ImagesMissing).await;
    let error = report.unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage);
    let message = error.to_string();
    assert!(
        message.contains("docker pull example/checker@sha256:"),
        "{message}"
    );
    assert!(
        message.contains("docker pull example/candidate@sha256:"),
        "{message}"
    );
    assert!(
        message.contains("Nothing is downloaded for you"),
        "{message}"
    );
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert_eq!(counters.shutdowns.load(Ordering::SeqCst), 1);
    assert!(!receipt(dir.path(), "s1").exists());
}

#[tokio::test]
async fn a_backend_that_cannot_run_checks_is_refused_before_anything_runs() {
    let dir = pack(1);
    let backend: Box<dyn Backend> = Box::new(LocalBackend::new());
    let error = qualify(&args(dir.path(), None), backend.as_ref())
        .await
        .unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage);
    let message = error.to_string();
    assert!(message.contains("independent checks"), "{message}");
    assert!(!receipt(dir.path(), "s1").exists());
}

// (f) A receipt path that is a symlink could redirect the write; refuse it.
#[tokio::test]
async fn a_symlinked_receipt_path_is_refused_and_its_target_untouched() {
    let dir = pack(1);
    let loaded = load_pack(dir.path()).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("precious.txt");
    fs::write(&target, "keep me").unwrap();
    std::os::unix::fs::symlink(&target, receipt(dir.path(), "s1")).unwrap();

    let backend = LocalWithStubChecks::new(Judge::ByMarker);
    let counters = backend.counters();
    let report = qualify_loaded(&loaded, dir.path(), None, &backend)
        .await
        .unwrap();
    assert_eq!(report.exit_code(), ExitCode::RunError);
    assert!(failed(&report, "s1").contains("symlink"));
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep me");
    assert!(
        fs::symlink_metadata(receipt(dir.path(), "s1"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[tokio::test]
async fn loading_a_pack_whose_receipt_is_a_symlink_is_refused_too() {
    let dir = pack(1);
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("precious.txt");
    fs::write(&target, "keep me").unwrap();
    std::os::unix::fs::symlink(&target, receipt(dir.path(), "s1")).unwrap();
    let (report, counters) = qualify_with(dir.path(), None, Judge::ByMarker).await;
    assert!(report.unwrap_err().to_string().contains("symlink"));
    assert_eq!(counters.evaluations.load(Ordering::SeqCst), 0);
    assert_eq!(fs::read_to_string(&target).unwrap(), "keep me");
}

// (g) The command line.
fn bin() -> Command {
    Command::cargo_bin("context-yield").unwrap()
}

#[test]
fn qualify_on_a_missing_folder_is_a_run_error_with_a_clear_message() {
    let dir = tempfile::tempdir().unwrap();
    bin()
        .args(["pack", "qualify"])
        .arg(dir.path().join("no-such-pack"))
        .assert()
        .code(1)
        .stderr(contains("no-such-pack"));
}

#[test]
fn qualify_without_a_folder_is_a_usage_error() {
    bin().args(["pack", "qualify"]).assert().code(2);
}

#[test]
fn help_lists_the_qualify_command_and_its_scenario_option() {
    bin()
        .args(["pack", "--help"])
        .assert()
        .success()
        .stdout(contains("qualify"));
    bin()
        .args(["pack", "qualify", "--help"])
        .assert()
        .success()
        .stdout(contains("--scenario"))
        .stdout(contains("PACK_DIR"));
}
