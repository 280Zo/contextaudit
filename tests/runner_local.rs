use std::fs;
use std::path::{Path, PathBuf};

use contextaudit::cli::{BackendKind, RunArgs};
use contextaudit::error::RunError;
use contextaudit::events::RunEvent;
use contextaudit::runner::{RunOptions, RunResult, run_with_backend};
use contextaudit::variant::Variant;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
mod support;

const BASELINE: &str = "Write clean code.";
const CANDIDATE: &str =
    "Write clean code. CTXY-SECURE: never call unsafe APIs and validate every input before use.";

struct Fixture {
    dir: TempDir,
    args: RunArgs,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in [("baseline", BASELINE), ("candidate", CANDIDATE)] {
            fs::create_dir(dir.path().join(name)).unwrap();
            fs::write(dir.path().join(name).join("AGENTS.md"), text).unwrap();
        }
        let args = RunArgs {
            pack: dir.path().join("synthetic-pack"),
            baseline: dir.path().join("baseline"),
            candidate: dir.path().join("candidate"),
            assistants: vec!["mock=aware".parse().unwrap()],
            trials: 2,
            output: dir.path().join("out"),
            backend: BackendKind::Local,
            blocking: false,
            plain: true,
            claude_login: None,
            scenarios: Vec::new(),
            margins: Vec::new(),
        };
        support::synthetic_pack(&args.pack, 5);
        Self { dir, args }
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }
}

/// Runs to the end, collecting every event. With `cancel_after_first`, the
/// token is cancelled as soon as the first trial finishes.
async fn run_collect(
    args: &RunArgs,
    cancel_after_first: bool,
) -> (Result<RunResult, RunError>, Vec<RunEvent>) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let consumer = async {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            if cancel_after_first && matches!(event, RunEvent::TrialFinished { .. }) {
                cancel.cancel();
            }
            events.push(event);
        }
        events
    };
    // The checks are unavailable in this stand-in, so nothing here is graded.
    let backend = support::LocalWithStubChecks::new(support::Judge::Unavailable);
    let options = RunOptions::default();
    tokio::join!(
        run_with_backend(args, tx, cancel.clone(), &options, Box::new(backend)),
        consumer
    )
}

fn rows(run_dir: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(run_dir.join("trials.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[tokio::test]
async fn cancelled_run_reports_saved_artifacts_when_shutdown_fails() {
    let fx = Fixture::new();
    let (tx, _rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = run_with_backend(
        &fx.args,
        tx,
        cancel,
        &RunOptions::default(),
        Box::new(support::LocalWithStubChecks::new(
            support::Judge::ShutdownFails,
        )),
    )
    .await
    .unwrap_err();
    let dir = fs::read_dir(fx.out())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let message = err.to_string();
    assert!(message.contains("scripted shutdown failure"), "{message}");
    assert!(message.contains("0/30 trials completed"), "{message}");
    assert!(message.contains(dir.to_str().unwrap()), "{message}");
    assert_eq!(json(&dir.join("summary.json"))["complete"], false);
}

#[tokio::test]
async fn writes_one_row_per_trial() {
    let fx = Fixture::new();
    let (result, events) = run_collect(&fx.args, false).await;
    let result = result.unwrap();
    assert!(result.complete);
    assert_eq!(result.run_dir.parent().unwrap(), fx.out());
    let rows = rows(&result.run_dir);
    assert_eq!(rows.len(), 30);
    for row in &rows {
        assert_eq!(row["schema"], 2);
        assert_eq!(row["assistant"], "mock");
        assert_eq!(row["model"], "aware");
    }
    let report = fs::read_to_string(result.run_dir.join("report.md")).unwrap();
    assert!(report.contains("Result: candidate"), "{report}");
    assert!(report.contains("synthetic-scheduler"), "{report}");

    let manifest = json(&result.run_dir.join("manifest.json"));
    assert_eq!(manifest["schema"], 2);
    assert_eq!(manifest["complete"], true);
    assert_eq!(manifest["pack"]["name"], "synthetic-scheduler");
    assert_eq!(manifest["backend"], "local");
    assert_eq!(manifest["grading"].as_array().unwrap().len(), 5);
    assert_eq!(manifest["coverage"]["qualified"], 5);
    assert_eq!(manifest["coverage"]["diagnostic_only"], 0);
    assert_eq!(
        manifest["coverage"]["scenarios"].as_array().unwrap().len(),
        5
    );
    let contextaudit::artifacts::compat::ReadRun::Current(read) =
        contextaudit::artifacts::compat::read_run(&result.run_dir).unwrap()
    else {
        panic!("new run was read as legacy")
    };
    assert_eq!(read.trials.len(), 30);
    for event in events {
        if let RunEvent::TrialFinished { index, record } = event {
            let unboxed: &contextaudit::trial::TrialRecord = record.as_ref();
            assert_eq!(unboxed, &read.trials[index]);
            assert_eq!(record.schema, 2);
            assert_eq!(record.grading_elapsed_ms, 0);
            assert_eq!(record.grading_digest.len(), 64);
            let text = serde_json::to_string(&record).unwrap();
            assert_eq!(text.matches("\"schema\"").count(), 1);
            assert_eq!(text, serde_json::to_string(unboxed).unwrap());
            assert_eq!(
                serde_json::to_value(&record).unwrap(),
                serde_json::to_value(&read.trials[index]).unwrap()
            );
        }
    }
    assert_eq!(manifest["settings"]["trials"], 2);
    assert_eq!(manifest["settings"]["seed"], 42);
    assert_eq!(manifest["settings"]["resamples"], 10_000);
    assert_eq!(manifest["settings"]["min_pairs"], 10);
    assert_eq!(manifest["settings"]["margins"]["pass_rate"], 0.02);
    assert_eq!(
        manifest["variants"]["candidate"]["files"][0]["path"],
        "AGENTS.md"
    );
    assert_eq!(manifest["assistants"][0]["image"], "busybox:1.37");

    let summary = json(&result.run_dir.join("summary.json"));
    assert_eq!(summary["schema"], 2);
    assert_eq!(summary["complete"], true);
    assert_eq!(summary["counts"]["total"], 30);
    let cvb = &summary["pairs"][0]["candidate_vs_baseline"];
    assert_eq!(cvb["n_pairs"], 0);
    assert_eq!(cvb["measures"]["pass_rate"]["change"], "inconclusive");
    assert!(cvb["measures"]["pass_rate"]["interval"].is_null());
    assert_eq!(summary["counts"]["error"], 30);
    assert_eq!(result.summary.counts.total, 30);

    let id = result.run_dir.file_name().unwrap().to_str().unwrap();
    let (stamp, hex) = id.split_once('-').unwrap();
    assert_eq!(stamp.len(), 16, "{id}");
    assert!(stamp.ends_with('Z') && stamp.as_bytes()[8] == b'T', "{id}");
    assert_eq!(hex.len(), 4);
    assert!(hex.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
    assert_eq!(summary["run_id"], id);
}

#[tokio::test]
async fn synthetic_qualification_does_not_enable_evaluator_execution() {
    let fx = Fixture::new();
    let (result, _) = run_collect(&fx.args, false).await;
    let rows = rows(&result.unwrap().run_dir);
    for row in rows {
        assert_eq!(row["outcome"], "error", "{row}");
        let checks = row["checks"].as_array().unwrap();
        assert!(!checks.is_empty());
        for check in checks {
            assert_eq!(check["required"], true);
            assert_eq!(check["status"], "unscored");
            assert!(
                check["detail"]
                    .as_str()
                    .unwrap()
                    .contains("did not complete")
            );
            assert!(check.get("passed").is_none());
        }
    }
}

#[tokio::test]
async fn variant_order_is_none_baseline_candidate() {
    let fx = Fixture::new();
    let (result, _) = run_collect(&fx.args, false).await;
    let rows = rows(&result.unwrap().run_dir);
    let order: Vec<(String, u64, String)> = rows
        .iter()
        .map(|r| {
            (
                r["scenario_id"].as_str().unwrap().to_owned(),
                r["trial_index"].as_u64().unwrap(),
                r["variant"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let first_scenario = order[0].0.clone();
    assert_eq!(
        &order[..6],
        &[
            (first_scenario.clone(), 0, "none".to_owned()),
            (first_scenario.clone(), 0, "baseline".to_owned()),
            (first_scenario.clone(), 0, "candidate".to_owned()),
            (first_scenario.clone(), 1, "none".to_owned()),
            (first_scenario.clone(), 1, "baseline".to_owned()),
            (first_scenario, 1, "candidate".to_owned()),
        ]
    );
    for chunk in order.chunks(3) {
        let variants: Vec<&str> = chunk.iter().map(|c| c.2.as_str()).collect();
        assert_eq!(variants, ["none", "baseline", "candidate"]);
    }
}

#[tokio::test]
async fn events_cover_every_trial() {
    let fx = Fixture::new();
    let (result, events) = run_collect(&fx.args, false).await;
    let result = result.unwrap();
    assert!(matches!(
        &events[1],
        RunEvent::RunStarted { total: 30, run_id } if Some(run_id.as_str()) == result.run_dir.file_name().and_then(|n| n.to_str())
    ));
    let started: Vec<(usize, Variant)> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::TrialStarted { index, variant, .. } => Some((*index, *variant)),
            _ => None,
        })
        .collect();
    let finished: Vec<usize> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::TrialFinished { index, .. } => Some(*index),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 30);
    assert_eq!(finished, (0..30).collect::<Vec<_>>());
    assert_eq!(started[0], (0, Variant::None));
    let run_finished: Vec<bool> = events
        .iter()
        .filter_map(|e| match e {
            RunEvent::RunFinished { complete, .. } => Some(*complete),
            _ => None,
        })
        .collect();
    assert_eq!(run_finished, [true]);
    assert!(matches!(events.last(), Some(RunEvent::RunFinished { .. })));
}

#[tokio::test]
async fn bad_pack_creates_no_run_dir() {
    let mut fx = Fixture::new();
    fx.args.pack = fx.dir.path().join("no-such-pack");
    let (result, events) = run_collect(&fx.args, false).await;
    assert!(matches!(result, Err(RunError::Pack(_))), "{result:?}");
    assert!(events.is_empty());
    assert!(!fx.out().exists());
}

#[tokio::test]
async fn duplicate_margin_is_usage_error_before_any_trial() {
    let mut fx = Fixture::new();
    fx.args.margins = vec!["time=10".parse().unwrap(), "time=20".parse().unwrap()];
    let (result, events) = run_collect(&fx.args, false).await;
    let err = result.unwrap_err();
    assert!(matches!(err, RunError::Usage(_)), "{err:?}");
    assert!(err.to_string().contains("time"), "{err}");
    assert!(events.is_empty());
    assert!(!fx.out().exists());
}

#[tokio::test]
async fn bad_variant_folder_creates_no_run_dir() {
    let mut fx = Fixture::new();
    fx.args.candidate = fx.dir.path().join("missing");
    let (result, _) = run_collect(&fx.args, false).await;
    let err = result.unwrap_err();
    assert!(err.to_string().starts_with("candidate folder"), "{err}");
    assert!(!fx.out().exists());
}

/// Needs a running Docker daemon and the pinned busybox image.
#[tokio::test]
#[ignore]
async fn docker_cancel_removes_run_containers() {
    use std::collections::HashMap;

    use bollard::Docker;
    use bollard::query_parameters::ListContainersOptionsBuilder;

    let mut fx = Fixture::new();
    fx.args.backend = BackendKind::Docker;
    let (result, _) = run_collect(&fx.args, true).await;
    let result = result.unwrap();
    assert!(!result.complete);
    let run_id = result.run_dir.file_name().unwrap().to_str().unwrap();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let filters = HashMap::from([("label", vec![format!("contextaudit.run={run_id}")])]);
    let options = ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    let left = docker.list_containers(Some(options)).await.unwrap();
    assert!(left.is_empty(), "{left:?}");
    let rows = rows(&result.run_dir);
    assert!(!rows.is_empty() && rows.len() < 30, "{}", rows.len());
    assert_eq!(
        json(&result.run_dir.join("manifest.json"))["backend"],
        "docker"
    );
}

#[tokio::test]
async fn cancel_writes_incomplete_artifacts() {
    let fx = Fixture::new();
    let (result, events) = run_collect(&fx.args, true).await;
    let result = result.unwrap();
    assert!(!result.complete);
    let manifest = json(&result.run_dir.join("manifest.json"));
    assert_eq!(manifest["complete"], false);
    let summary = json(&result.run_dir.join("summary.json"));
    assert_eq!(summary["complete"], false);
    let rows = rows(&result.run_dir);
    assert!(!rows.is_empty() && rows.len() < 30, "{}", rows.len());
    assert_eq!(summary["counts"]["total"], rows.len());
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunFinished {
            complete: false,
            report: Some(_),
            ..
        })
    ));
    let report = fs::read_to_string(result.run_dir.join("report.md")).unwrap();
    assert!(report.contains("Run cancelled"), "{report}");
}
