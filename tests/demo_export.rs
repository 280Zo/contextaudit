use std::path::Path;
use std::sync::OnceLock;

use context_yield::artifacts::Manifest;
use context_yield::demo::fixtures::{DemoCase, load};
use context_yield::demo::replay::{DemoReplay, ReplayCursor, build};
use context_yield::demo::{DemoOptions, export};
use context_yield::render::dashboard::DashboardState;
use context_yield::trial::TrialRecord;
use context_yield::verdict::Summary;

fn sample() -> &'static (DemoReplay, DashboardState, DemoOptions) {
    static SAMPLE: OnceLock<(DemoReplay, DashboardState, DemoOptions)> = OnceLock::new();
    SAMPLE.get_or_init(|| {
        let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
        let mut state = DashboardState::new(42);
        let mut cursor = ReplayCursor::new(&replay);
        while cursor.advance(&mut state).unwrap() {}
        let options = DemoOptions {
            case: DemoCase::Improvement,
            seed: 42,
            speed: 1.0,
            paused: false,
            plain: true,
            output: None,
        };
        (replay, state, options)
    })
}

// Catches exports masquerading as measured artifacts or omitting fixture/settings provenance.
#[test]
fn exported_envelope_is_synthetic_and_normal_readers_reject_it() {
    let (replay, state, options) = sample();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("demo-improvement.json");
    export::write(&path, replay, state, options).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(data["kind"], "context-yield-demo");
    assert_eq!(data["schema"], 1);
    assert_eq!(data["synthetic"], true);
    assert_eq!(data["case"], "improvement");
    assert_eq!(data["complete"], true);
    assert_eq!(data["settings"]["seed"], 42);
    assert_eq!(data["settings"]["speed"], 1.0);
    assert_eq!(data["settings"]["paused"], false);
    assert_eq!(data["fixture_sha256"], replay.fixture_sha256());
    assert_eq!(data["synthetic_records"].as_array().unwrap().len(), 36);
    assert_eq!(data["summary"]["overall"], "pass");
    assert!(data["warning"].as_str().unwrap().contains("SYNTHETIC DATA"));
    for (item, fixture) in data["fixture_files"]
        .as_array()
        .unwrap()
        .iter()
        .zip(replay.fixture_files())
    {
        assert_eq!(item["path"], fixture.path());
        assert_eq!(item["sha256"], fixture.sha256());
    }
    assert_eq!(
        data["fixture_files"].as_array().unwrap().len(),
        replay.fixture_files().len()
    );
    assert!(serde_json::from_slice::<TrialRecord>(&bytes).is_err());
    assert!(serde_json::from_slice::<Manifest>(&bytes).is_err());
    assert!(serde_json::from_slice::<Summary>(&bytes).is_err());
    for name in ["manifest.json", "summary.json", "trials.jsonl"] {
        std::fs::write(dir.path().join(name), &bytes).unwrap();
    }
    assert!(context_yield::artifacts::compat::read_run(dir.path()).is_err());
}

// Catches accidental normal-artifact filenames and silent overwrite of a prior capture.
#[test]
fn export_requires_demo_filename_and_never_clobbers() {
    let (replay, state, options) = sample();
    let dir = tempfile::tempdir().unwrap();
    for name in ["summary.json", "demo-file.txt", "demo-.json"] {
        assert!(export::write(&dir.path().join(name), replay, state, options).is_err());
        assert!(!dir.path().join(name).exists());
    }
    let existing = dir.path().join("demo-existing.json");
    std::fs::write(&existing, b"keep me").unwrap();
    assert!(export::write(&existing, replay, state, options).is_err());
    assert_eq!(std::fs::read(existing).unwrap(), b"keep me");
    assert!(export::validate_path(Path::new("demo-good.json")).is_ok());
}

#[cfg(unix)]
#[test]
fn export_refuses_existing_or_dangling_symlinks() {
    let (replay, state, options) = sample();
    let dir = tempfile::tempdir().unwrap();
    for exists in [false, true] {
        let target = dir.path().join(if exists { "target" } else { "missing" });
        if exists {
            std::fs::write(&target, b"unchanged").unwrap();
        }
        let link = dir.path().join(if exists {
            "demo-link.json"
        } else {
            "demo-dangling.json"
        });
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(export::write(&link, replay, state, options).is_err());
        assert_eq!(target.exists(), exists);
        if exists {
            assert_eq!(std::fs::read(target).unwrap(), b"unchanged");
        }
    }
}

// Catches declaring cancelled/unsupported demonstrations complete or fabricating a summary.
#[test]
fn unsupported_and_cancelled_exports_keep_their_run_states() {
    for case in [DemoCase::UnsupportedCoverage, DemoCase::Cancellation] {
        let replay = build(&load(case).unwrap(), 42).unwrap();
        let mut state = DashboardState::new(42);
        let mut cursor = ReplayCursor::new(&replay);
        while cursor.advance(&mut state).unwrap() {}
        let options = DemoOptions {
            case,
            seed: 42,
            speed: 1.0,
            paused: false,
            plain: true,
            output: None,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("demo-state.json");
        export::write(&path, &replay, &state, &options).unwrap();
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(data["complete"], false);
        if case == DemoCase::UnsupportedCoverage {
            assert!(data["summary"].is_null());
            assert_eq!(data["skipped"].as_array().unwrap().len(), 1);
            assert!(data["synthetic_records"].as_array().unwrap().is_empty());
        } else {
            assert_eq!(data["cancelled"], true);
            assert_eq!(data["synthetic_records"].as_array().unwrap().len(), 24);
            assert_eq!(data["summary"]["complete"], false);
        }
    }
}
