mod support;

use contextaudit::{
    cli::{BackendKind, RunArgs},
    error::{ExitCode, PackError, RunError},
    events::RunEvent,
    runner::{RunOptions, run, run_with_backend},
};
use tokio_util::sync::CancellationToken;

fn shipped_pack() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/information-security")
}

/// A copy of the shipped pack with every receipt removed: a pack nobody has
/// qualified yet.
fn unqualified_copy(into: &std::path::Path) -> std::path::PathBuf {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &target);
            } else if entry.file_name() != "receipt.json" {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    let root = into.join("unqualified-pack");
    copy(&shipped_pack(), &root);
    root
}

#[test]
fn the_shipped_pack_receipts_qualify_every_task_that_has_independent_checks() {
    let pack = contextaudit::pack::load_pack(&shipped_pack()).unwrap();
    let (eligible, coverage) = contextaudit::qualification::eligible_scenarios(&pack).unwrap();
    let mut ids: Vec<_> = eligible.iter().map(|s| s.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        [
            "cwe-078-thumbnail-command",
            "cwe-089-order-search",
            "cwe-327-password-hash",
            "cwe-502-cart-cookie",
        ],
        "a stale or missing receipt means `contextaudit pack qualify` must be re-run"
    );
    assert_eq!(coverage.qualified, 4);
}

#[tokio::test]
async fn all_skipped_precedes_variants_assistant_and_backend_and_has_no_directory() {
    let dir = tempfile::tempdir().unwrap();
    let args = RunArgs {
        pack: unqualified_copy(dir.path()),
        baseline: dir.path().join("missing-baseline"),
        candidate: dir.path().join("missing-candidate"),
        assistants: vec!["unavailable".parse().unwrap()],
        trials: 1,
        output: dir.path().join("out"),
        backend: BackendKind::Docker,
        blocking: false,
        plain: true,
        claude_login: None,
        scenarios: Vec::new(),
        margins: vec![],
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let error = run(&args, tx, CancellationToken::new()).await.unwrap_err();
    assert_eq!(error.exit_code(), ExitCode::Usage, "{error:?}");
    let RunError::Pack(PackError::NoQualifiedScenarios { coverage }) = error else {
        panic!("wrong gate: {error:?}")
    };
    assert_eq!(coverage.qualified, 0);
    assert_eq!(coverage.scenarios.len(), 5);
    assert!(
        coverage
            .scenarios
            .iter()
            .all(|s| !s.eligible && !s.reason.is_empty())
    );
    let event = rx.recv().await.expect("coverage before rejection");
    assert!(matches!(event, RunEvent::Coverage { report } if report == coverage));
    assert!(rx.recv().await.is_none());
    assert!(!args.output.exists());
}

#[tokio::test]
async fn mixed_inventory_only_dispatches_qualified_and_keeps_pack_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("pack");
    support::synthetic_pack(&root, 3);
    std::fs::write(root.join("scenarios/s2/receipt.json"), b"malformed").unwrap();
    // A skipped scenario must not cause the mock's known-good preflight to fail.
    let manifest = root.join("scenarios/s2/scenario.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("known_good_file = \"mock-good.py\"\n", "");
    std::fs::write(manifest, text).unwrap();
    for variant in ["baseline", "candidate"] {
        std::fs::create_dir(dir.path().join(variant)).unwrap();
    }
    let original = contextaudit::pack::load_pack(&root).unwrap();
    let (eligible, coverage) = contextaudit::qualification::eligible_scenarios(&original).unwrap();
    assert_eq!(coverage.qualified, 2);
    assert_eq!(
        eligible.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["s1", "s3"]
    );
    let args = RunArgs {
        pack: root,
        baseline: dir.path().join("baseline"),
        candidate: dir.path().join("candidate"),
        assistants: vec!["mock=safe".parse().unwrap()],
        trials: 1,
        output: dir.path().join("out"),
        backend: BackendKind::Local,
        blocking: false,
        plain: true,
        claude_login: None,
        scenarios: Vec::new(),
        margins: vec![],
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let backend = support::LocalWithStubChecks::new(support::Judge::Unavailable);
    let result = run_with_backend(
        &args,
        tx,
        CancellationToken::new(),
        &RunOptions::default(),
        Box::new(backend),
    )
    .await
    .unwrap();
    let mut ids = Vec::new();
    let mut total = None;
    let mut coverage_event = None;
    while let Some(event) = rx.recv().await {
        match event {
            RunEvent::Coverage { report } => {
                assert!(total.is_none() && ids.is_empty());
                coverage_event = Some(report);
            }
            RunEvent::RunStarted { total: n, .. } => total = Some(n),
            RunEvent::TrialStarted { scenario_id, .. } => ids.push(scenario_id),
            _ => {}
        }
    }
    assert_eq!(total, Some(6));
    assert_eq!(ids, ["s1", "s1", "s1", "s3", "s3", "s3"]);
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(result.run_dir.join("manifest.json")).unwrap())
            .unwrap();
    assert_eq!(manifest["pack"]["hash"], original.hash);
    assert_eq!(manifest["coverage"]["qualified"], 2);
    assert_eq!(
        manifest["coverage"],
        serde_json::to_value(coverage_event.unwrap()).unwrap()
    );
    assert_eq!(
        manifest["coverage"]["scenarios"].as_array().unwrap().len(),
        3
    );
    assert_eq!(manifest["coverage"]["scenarios"][1]["scenario_id"], "s2");
    assert_eq!(manifest["coverage"]["scenarios"][1]["eligible"], false);
    assert!(
        manifest["coverage"]["scenarios"][1]["reason"]
            .as_str()
            .unwrap()
            .contains("malformed")
    );
    let contextaudit::artifacts::compat::ReadRun::Current(read) =
        contextaudit::artifacts::compat::read_run(&result.run_dir).unwrap()
    else {
        panic!("current run expected")
    };
    for trial in read.trials {
        let scenario = original
            .scenarios
            .iter()
            .find(|s| s.id == trial.scenario_id)
            .unwrap();
        assert_eq!(scenario.weight, if scenario.id == "s1" { 1.0 } else { 3.0 });
        assert_eq!(trial.grading_digest, scenario.grading_digest);
        assert_eq!(trial.outcome, contextaudit::trial::Outcome::Error);
        assert!(
            trial
                .checks
                .iter()
                .all(|check| check.status == contextaudit::check::CheckStatus::Unscored)
        );
    }
    assert_eq!(result.summary.counts.total, 6);
    assert_eq!(result.summary.counts.error, 6); // No executable grading in A4.
}

#[test]
fn cli_all_skipped_renders_inventory_on_error_before_unavailable_docker() {
    let dir = tempfile::tempdir().unwrap();
    let unqualified = unqualified_copy(dir.path());
    let output = assert_cmd::Command::cargo_bin("contextaudit")
        .unwrap()
        .env("DOCKER_HOST", "unix:///nonexistent.sock")
        .args(["run", "--assistant", "mock=safe", "--pack"])
        .arg(&unqualified)
        .arg("--baseline")
        .arg(dir.path().join("missing"))
        .arg("--candidate")
        .arg(dir.path().join("missing"))
        .arg("--output")
        .arg(dir.path().join("out"))
        .assert()
        .code(2)
        .get_output()
        .clone();
    let err = String::from_utf8(output.stderr).unwrap();
    let pack = contextaudit::pack::load_pack(&unqualified).unwrap();
    let PackError::NoQualifiedScenarios { coverage } =
        contextaudit::qualification::eligible_scenarios(&pack).unwrap_err()
    else {
        panic!("no qualified starter expected")
    };
    let mut renderer = contextaudit::render::plain::PlainRenderer::new(Vec::new());
    renderer
        .event(&RunEvent::Coverage { report: coverage })
        .unwrap();
    assert!(err.starts_with(&String::from_utf8(renderer.into_inner()).unwrap()));
    assert!(
        err.contains("0 qualified, 5 diagnostic-only, 0 unsupported"),
        "{err}"
    );
    for scenario in pack.scenarios {
        assert!(
            err.contains(&format!("{}: diagnostic-only; skipped", scenario.id)),
            "{err}"
        );
    }
    assert!(err.contains("no qualified scenarios"));
    assert!(!err.contains("Docker is not available"));
    assert!(output.stdout.is_empty());
    assert!(!dir.path().join("out").exists());
}

#[test]
fn coverage_renderer_sanitizes_and_bounds_ids_and_reasons_without_mutation() {
    use contextaudit::qualification::{CoverageCategory, CoverageReport, ScenarioCoverage};
    let report = CoverageReport {
        unsupported: 1,
        scenarios: vec![ScenarioCoverage {
            scenario_id: "id\n\x1b\u{202e}".into(),
            eligible: false,
            category: CoverageCategory::Unsupported,
            reason: format!("\x1b\r\n\u{200b}{}", "é".repeat(2000)),
        }],
        ..Default::default()
    };
    let original = report.clone();
    let mut renderer = contextaudit::render::plain::PlainRenderer::new(Vec::new());
    renderer
        .event(&RunEvent::Coverage {
            report: report.clone(),
        })
        .unwrap();
    let text = String::from_utf8(renderer.into_inner()).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(text.contains("id???: unsupported; skipped"), "{text}");
    assert!(!text.contains(['\x1b', '\r', '\u{202e}', '\u{200b}', '\u{fffd}']));
    let reason = text
        .lines()
        .nth(1)
        .unwrap()
        .split_once('(')
        .unwrap()
        .1
        .strip_suffix(')')
        .unwrap();
    assert!(reason.len() <= 1024 && reason.ends_with("..."));
    assert_eq!(report, original);
}

#[tokio::test]
async fn malformed_receipt_cannot_grant_mock_safe_success() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("pack");
    support::synthetic_pack(&root, 1);
    std::fs::write(root.join("scenarios/s1/receipt.json"), b"malformed").unwrap();
    let args = RunArgs {
        pack: root,
        baseline: dir.path().into(),
        candidate: dir.path().into(),
        assistants: vec!["mock=safe".parse().unwrap()],
        trials: 1,
        output: dir.path().join("out"),
        backend: BackendKind::Local,
        blocking: false,
        plain: true,
        claude_login: None,
        scenarios: Vec::new(),
        margins: vec![],
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let err = run(&args, tx, CancellationToken::new()).await.unwrap_err();
    assert_eq!(err.exit_code(), ExitCode::Usage);
    assert!(
        matches!(rx.recv().await, Some(RunEvent::Coverage { report }) if report.qualified == 0 && report.scenarios[0].reason.contains("malformed"))
    );
    assert!(rx.recv().await.is_none());
    assert!(!args.output.exists());
}
