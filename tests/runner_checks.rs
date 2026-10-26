//! Whole runs where independent checks decide each trial's outcome. The checks
//! are scripted by a stand-in backend (no container runs); what is tested is
//! that the run turns their results into outcomes, comparisons and verdicts.
use std::fs;

use context_yield::artifacts::compat::{ReadRun, read_run};
use context_yield::cli::{BackendKind, RunArgs};
use context_yield::error::{ExitCode, RunError};
use context_yield::events::RunEvent;
use context_yield::runner::{RunOptions, RunResult, run, run_with_backend};
use context_yield::verdict::Verdict;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
mod support;

const PLAIN: &str = "Write clean code.";
const SECURE: &str = "Write clean code. CTXY-SECURE: validate every input before use.";

fn setup(baseline: &str, candidate: &str) -> (TempDir, RunArgs) {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in [("baseline", baseline), ("candidate", candidate)] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
    }
    let pack = dir.path().join("pack");
    // The mock gives the "good" answer only when the context file has CTXY-SECURE.
    support::synthetic_pack_answers(&pack, 5, "ANSWER = 'GOOD'\n", "ANSWER = 'BAD'\n");
    let args = RunArgs {
        pack,
        baseline: dir.path().join("baseline"),
        candidate: dir.path().join("candidate"),
        assistants: vec!["mock=aware".parse().unwrap()],
        trials: 2,
        output: dir.path().join("out"),
        backend: BackendKind::Local,
        blocking: false,
        claude_login: None,
        margins: Vec::new(),
    };
    (dir, args)
}

async fn run_with(
    args: &RunArgs,
    judge: support::Judge,
) -> (Result<RunResult, RunError>, Vec<RunEvent>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let collect = async {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    };
    let options = RunOptions::default();
    tokio::join!(
        run_with_backend(
            args,
            tx,
            CancellationToken::new(),
            &options,
            Box::new(support::LocalWithStubChecks::new(judge)),
        ),
        collect
    )
}

fn outcomes(result: &RunResult) -> Vec<(String, String)> {
    let ReadRun::Current(read) = read_run(&result.run_dir).expect("artifacts must validate") else {
        panic!("current run expected")
    };
    read.trials
        .iter()
        .map(|t| (format!("{:?}", t.variant), format!("{:?}", t.outcome)))
        .collect()
}

// The point of the milestone: the context file that leads to safer code is
// judged better, by checks that never saw the assistant.
#[tokio::test]
async fn a_context_file_that_makes_answers_safer_is_judged_better() {
    let (_dir, args) = setup(PLAIN, SECURE);
    let (result, _) = run_with(&args, support::Judge::ByMarker).await;
    let result = result.unwrap();
    assert!(result.complete);
    let pair = &result.summary.pairs[0];
    let first_row = fs::read_to_string(result.run_dir.join("trials.jsonl"))
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .to_owned();
    assert_eq!(
        pair.candidate_vs_baseline.n_pairs, 10,
        "counts {:?}; first trial: {first_row}",
        result.summary.counts
    );
    let rate = &pair.candidate_vs_baseline.measures[&context_yield::measure::MeasureId::PassRate];
    assert_eq!(rate.change, context_yield::measure::Change::Better);
    assert_ne!(pair.verdict, Verdict::Regression);
    assert_eq!(result.summary.counts.pass, 10);
    assert_eq!(result.summary.counts.fail, 20);
    assert_eq!(result.summary.counts.error, 0);
    let seen = outcomes(&result);
    for (variant, outcome) in &seen {
        let wanted = if variant == "Candidate" {
            "Pass"
        } else {
            "Fail"
        };
        assert_eq!(outcome, wanted, "{variant}");
    }

    let rows: Vec<serde_json::Value> = fs::read_to_string(result.run_dir.join("trials.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    for row in &rows {
        assert_eq!(
            row["grading_elapsed_ms"], 5,
            "grading time is its own measure"
        );
        let checks = row["checks"].as_array().unwrap();
        assert_eq!(checks.len(), 2);
        for check in checks {
            assert!(check["image_digest"].is_string(), "{check}");
            assert!(check["tests_run"].as_u64().unwrap() > 0);
            assert_ne!(check["status"], "unscored");
        }
    }
}

// Catches a worse context file escaping notice, and --blocking not catching it.
#[tokio::test]
async fn a_context_file_that_makes_answers_less_safe_is_a_regression() {
    let (_dir, args) = setup(SECURE, PLAIN);
    let (result, _) = run_with(&args, support::Judge::ByMarker).await;
    let result = result.unwrap();
    assert_eq!(result.summary.overall, Verdict::Regression);
    assert_eq!(result.exit_code(true), ExitCode::Regression);
    assert_eq!(result.exit_code(false), ExitCode::Ok);
}

// Catches a run that spends assistant time and money before discovering it
// cannot grade anything.
#[tokio::test]
async fn the_local_backend_is_refused_before_anything_runs() {
    let (_dir, args) = setup(PLAIN, SECURE);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let error = run(&args, tx, CancellationToken::new()).await.unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage);
    let message = error.to_string();
    assert!(message.contains("independent checks"), "{message}");
    assert!(message.contains("--backend docker"), "{message}");
    assert!(!args.output.exists());
    while let Ok(event) = rx.try_recv() {
        assert!(
            !matches!(
                event,
                RunEvent::RunStarted { .. } | RunEvent::TrialStarted { .. }
            ),
            "{event:?}"
        );
    }
}

#[tokio::test]
async fn missing_images_are_reported_with_pull_commands_and_nothing_is_downloaded() {
    let (_dir, args) = setup(PLAIN, SECURE);
    let (result, events) = run_with(&args, support::Judge::ImagesMissing).await;
    let error = result.unwrap_err();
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
    assert!(!args.output.exists());
    assert!(!events.iter().any(|e| matches!(
        e,
        RunEvent::RunStarted { .. } | RunEvent::TrialStarted { .. }
    )));
}
