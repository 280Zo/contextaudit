use context_yield::check::{CheckStatus, Grade, grade};
use context_yield::demo::fixtures::{DemoCase, load};
use context_yield::demo::replay::build;
use context_yield::events::RunEvent;
use context_yield::measure::{Change, MeasureId};
use context_yield::render::dashboard::{DashboardInput, DashboardState};
use context_yield::trial::Outcome;
use context_yield::variant::Variant;
use context_yield::verdict::{Verdict, validate_grading_identity};
use sha2::{Digest, Sha256};

// Catches incorrect observations, exclusion, pair counts, completion, and verdict wiring.
#[test]
fn all_cases_compute_expected_states() {
    for seed in [0, 42, u64::MAX] {
        for (case, count, verdict) in [
            (DemoCase::Improvement, 36, Some(Verdict::Pass)),
            (DemoCase::Regression, 36, Some(Verdict::Regression)),
            (DemoCase::Unchanged, 36, Some(Verdict::Review)),
            (DemoCase::Tradeoff, 36, Some(Verdict::Review)),
            (DemoCase::InsufficientEvidence, 27, Some(Verdict::Review)),
            (DemoCase::CheckerError, 36, Some(Verdict::Review)),
            (DemoCase::Contamination, 36, Some(Verdict::Review)),
            (DemoCase::UnsupportedCoverage, 0, None),
            (DemoCase::Cancellation, 24, Some(Verdict::Review)),
        ] {
            let fixture = load(case).unwrap();
            let replay = build(&fixture, seed).unwrap();
            let again = build(&fixture, seed).unwrap();
            assert_eq!(
                format!("{:?}", replay.inputs),
                format!("{:?}", again.inputs)
            );
            let mut state = DashboardState::new(seed);
            for input in &replay.inputs {
                state.apply(input).unwrap();
            }
            assert_eq!(state.records().len(), count, "{case:?}");
            validate_grading_identity(state.records()).unwrap();
            assert_eq!(state.summary().map(|s| s.overall), verdict, "{case:?}");
            assert_eq!(fixture.expected_verdict(), verdict);
            assert_eq!(
                state.complete(),
                !matches!(case, DemoCase::Cancellation | DemoCase::UnsupportedCoverage)
            );
            if count == 0 {
                assert_eq!(state.scheduled(), 0);
                assert_eq!(state.skipped().len(), 1);
                assert!(!state.skipped()[0].1.is_empty());
                assert!(replay.inputs.iter().all(|i| matches!(
                    i,
                    DashboardInput::Skipped { .. } | DashboardInput::Run(RunEvent::Notice { .. })
                )));
                continue;
            }
            assert_eq!(
                state.scheduled(),
                if case == DemoCase::InsufficientEvidence {
                    27
                } else {
                    36
                }
            );
            let summary = state.summary().unwrap();
            assert_eq!(summary.counts.total, count);
            assert_eq!(summary.complete, state.complete());
            assert!(summary.run_id.starts_with("demo-"));
            assert_eq!(
                replay
                    .inputs
                    .iter()
                    .filter(|i| matches!(i, DashboardInput::Run(RunEvent::TrialStarted { .. })))
                    .count(),
                count
            );
            assert_eq!(
                replay
                    .inputs
                    .iter()
                    .filter(|i| matches!(i, DashboardInput::Run(RunEvent::TrialFinished { .. })))
                    .count(),
                count
            );
            assert_eq!(
                replay
                    .inputs
                    .iter()
                    .filter(|i| matches!(i, DashboardInput::Preview { .. }))
                    .count(),
                1
            );
            assert_eq!(
                replay
                    .inputs
                    .iter()
                    .filter(|i| matches!(i, DashboardInput::Cancelled))
                    .count(),
                usize::from(case == DemoCase::Cancellation)
            );
            match replay.inputs.last().unwrap() {
                DashboardInput::Run(RunEvent::RunFinished {
                    summary: emitted,
                    complete,
                }) => {
                    assert_eq!(emitted, summary);
                    assert_eq!(*complete, state.complete());
                }
                _ => panic!("missing final event for {case:?}"),
            }
            let pair = &summary.pairs[0];
            assert_eq!(pair.baseline_vs_none.n_pairs, count / 3);
            let excluded = matches!(case, DemoCase::CheckerError | DemoCase::Contamination);
            assert_eq!(
                pair.candidate_vs_baseline.n_pairs,
                if excluded { 0 } else { count / 3 }
            );
            assert_eq!(
                pair.candidate_vs_none.n_pairs,
                pair.candidate_vs_baseline.n_pairs
            );
            if excluded {
                assert_eq!(pair.reasons, ["No usable trials"]);
                for comparison in [&pair.candidate_vs_baseline, &pair.candidate_vs_none] {
                    assert_eq!(comparison.mcnemar_p, None);
                    assert!(
                        comparison
                            .measures
                            .values()
                            .all(|m| m.interval.is_none() && m.change == Change::Inconclusive)
                    );
                }
            } else {
                assert_eq!(
                    pair.candidate_vs_baseline.measures[&MeasureId::Cost].change,
                    Change::Absent
                );
            }
            let candidates: Vec<_> = state
                .records()
                .iter()
                .filter(|r| r.variant == Variant::Candidate)
                .collect();
            for r in state.records() {
                assert_eq!(r.assistant, "demo-scripted-assistant");
                assert_eq!(r.model.as_deref(), Some("demo-scripted-model"));
                assert_eq!(r.scenario_id, "demo-label-sort");
                let expected_outcome = match (case, r.variant) {
                    (DemoCase::Improvement, Variant::Baseline) if r.trial_index % 2 == 1 => {
                        Outcome::Fail
                    }
                    (DemoCase::Regression, Variant::Candidate) => Outcome::Fail,
                    (DemoCase::CheckerError, Variant::Candidate) => Outcome::Error,
                    (DemoCase::Contamination, Variant::Candidate) => Outcome::Contaminated,
                    _ => Outcome::Pass,
                };
                assert_eq!(r.outcome, expected_outcome);
                assert_eq!(r.usage.cost_usd, None);
                assert_eq!(r.usage.cache_read_tokens, None);
                assert_eq!(r.usage.cache_write_tokens, None);
                assert_eq!(r.elapsed_ms, 12_000);
                assert_eq!(r.usage.turns, Some(1));
                assert_eq!(r.checks.len(), 2);
                assert!(r.checks.iter().all(|c| c.required));
                assert_eq!(
                    r.checks[0].role,
                    context_yield::check::CheckRole::Functional
                );
                assert_eq!(
                    r.checks[1].role,
                    context_yield::check::CheckRole::DomainOutcome
                );
                assert_eq!(
                    r.usage.input_tokens,
                    Some(
                        if r.variant == Variant::Candidate
                            && matches!(case, DemoCase::Improvement | DemoCase::Tradeoff)
                        {
                            720
                        } else {
                            1_200
                        }
                    )
                );
                assert_eq!(
                    r.usage.output_tokens,
                    Some(
                        if r.variant == Variant::Candidate && case == DemoCase::Tradeoff {
                            400
                        } else {
                            200
                        }
                    )
                );
                for (check, reference) in r.checks.iter().zip(&state.records()[0].checks) {
                    assert_eq!(
                        (
                            &check.name,
                            &check.version,
                            check.role,
                            check.required,
                            &check.image_digest,
                            check.tests_run
                        ),
                        (
                            &reference.name,
                            &reference.version,
                            reference.role,
                            reference.required,
                            &reference.image_digest,
                            reference.tests_run
                        )
                    );
                }
            }
            match case {
                DemoCase::CheckerError => {
                    assert_eq!(summary.counts.error, 12);
                    assert!(candidates.iter().all(|r| r.outcome == Outcome::Error
                        && grade(&r.checks) == Grade::Unscored
                        && r.checks[1].status == CheckStatus::Unscored));
                    assert_eq!(
                        candidates
                            .iter()
                            .filter(|r| r.checks[0].status == CheckStatus::Fail)
                            .count(),
                        6
                    );
                }
                DemoCase::Contamination => {
                    assert_eq!(summary.counts.contaminated, 12);
                    assert!(candidates.iter().all(|r| r.outcome == Outcome::Contaminated
                        && !r.fingerprints.is_empty()
                        && grade(&r.checks) == Grade::Pass));
                    assert!(
                        state
                            .records()
                            .iter()
                            .filter(|r| r.variant != Variant::Candidate)
                            .all(|r| r.fingerprints.is_empty() && r.outcome == Outcome::Pass)
                    );
                }
                DemoCase::Regression => {
                    assert!(
                        candidates.iter().all(|r| r.outcome == Outcome::Fail
                            && r.checks[1].status == CheckStatus::Fail)
                    )
                }
                _ => {}
            }
        }
    }
}

// Catches hashing names instead of bytes, omission of context files, and digest conflation.
#[test]
fn fixture_inventory_hashes_original_embedded_bytes() {
    for case in DemoCase::ALL {
        let fixture = load(case).unwrap();
        let replay = build(&fixture, 42).unwrap();
        assert_eq!(replay.fixture_files().len(), fixture.files().len());
        for (embedded, retained) in fixture.files().iter().zip(replay.fixture_files()) {
            assert_eq!(embedded.path(), retained.path());
            assert_eq!(embedded.sha256(), retained.sha256());
            assert_eq!(embedded.bytes(), retained.bytes());
        }
        let mut files: Vec<_> = fixture.files().iter().collect();
        files.sort_by_key(|f| f.path());
        assert!(
            files
                .iter()
                .any(|f| f.path().ends_with("baseline/context.txt"))
        );
        assert!(
            files
                .iter()
                .any(|f| f.path().ends_with("candidate/context.txt"))
        );
        assert!(files.iter().all(|f| !f.path().ends_with("AGENTS.md")));
        let mut hash = Sha256::new();
        for file in files {
            hash.update((file.path().len() as u64).to_be_bytes());
            hash.update(file.path().as_bytes());
            hash.update((file.bytes().len() as u64).to_be_bytes());
            hash.update(file.bytes());
            assert_eq!(
                file.sha256(),
                Sha256::digest(file.bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
        }
        assert_eq!(
            replay.fixture_sha256(),
            hash.finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let grading = fixture
            .files()
            .iter()
            .find(|f| f.path() == "grading.toml")
            .unwrap();
        let mut grading_hash = Sha256::new();
        grading_hash.update(12_u64.to_be_bytes()); // byte length of grading.toml
        grading_hash.update(b"grading.toml");
        grading_hash.update((grading.bytes().len() as u64).to_be_bytes());
        grading_hash.update(grading.bytes());
        assert_eq!(
            fixture.grading_digest(),
            grading_hash
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        for input in &replay.inputs {
            if let DashboardInput::Run(RunEvent::TrialFinished { record, .. }) = input {
                assert_ne!(record.grading_digest, replay.fixture_sha256());
                assert_eq!(record.grading_digest, fixture.grading_digest());
            }
        }
    }
}

#[test]
fn case_names_are_kebab_case_and_unknown_cases_are_rejected() {
    use clap::ValueEnum;
    for name in [
        "improvement",
        "regression",
        "unchanged",
        "tradeoff",
        "insufficient-evidence",
        "checker-error",
        "contamination",
        "unsupported-coverage",
        "cancellation",
    ] {
        let case = DemoCase::from_str(name, false).unwrap();
        assert_eq!(case.as_str(), name);
        assert_eq!(serde_json::to_string(&case).unwrap(), format!("\"{name}\""));
        assert_eq!(
            serde_json::from_str::<DemoCase>(&format!("\"{name}\"")).unwrap(),
            case
        );
    }
    assert!(DemoCase::from_str("real-measurement", false).is_err());
    assert!(serde_json::from_str::<DemoCase>("\"real-measurement\"").is_err());
    let state = DashboardState::new(42);
    assert!(state.summary().is_none());
    assert!(!state.complete());
    assert!(state.records().is_empty());
}

// Catches validation accidentally scoped per assistant/model before summarizing.
#[test]
fn reducer_rejects_cross_model_identity_conflicts() {
    let replay = build(&load(DemoCase::Unchanged).unwrap(), 42).unwrap();
    let mut state = DashboardState::new(42);
    for input in &replay.inputs {
        if matches!(input, DashboardInput::Run(RunEvent::RunFinished { .. })) {
            let mut conflict = state.records()[0].clone();
            conflict.assistant = "demo-other-assistant".into();
            conflict.model = Some("demo-other-model".into());
            conflict.checks[0].version = "conflicting-synthetic-version".into();
            assert!(matches!(
                state.apply(&DashboardInput::Run(RunEvent::TrialFinished {
                    index: 36,
                    record: Box::new(conflict),
                })),
                Err(context_yield::demo::DemoError::Identity)
            ));
            assert!(state.summary().is_none());
            assert!(!state.complete());
            assert!(matches!(
                state.apply(input),
                Err(context_yield::demo::DemoError::Identity)
            ));
            assert!(state.summary().is_none());
            assert!(!state.complete());
            return;
        }
        state.apply(input).unwrap();
    }
    panic!("missing final event");
}

// Catches trusting an event's canned summary or filling in absent usage.
#[test]
fn reducer_calculates_from_records_and_preserves_missing_usage() {
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut state = DashboardState::new(42);
    for input in &replay.inputs {
        let mut input = input.clone();
        if let DashboardInput::Run(RunEvent::TrialFinished { record, .. }) = &mut input {
            record.usage.input_tokens = None;
            record.usage.output_tokens = None;
            record.usage.turns = None;
        }
        state.apply(&input).unwrap();
    }
    let summary = state.summary().unwrap();
    // The better pass rate is computed from the records; usage stays absent.
    assert_eq!(summary.overall, Verdict::Pass);
    assert_eq!(
        summary.pairs[0].candidate_vs_baseline.measures[&MeasureId::PassRate].change,
        Change::Better
    );
    for id in [
        MeasureId::InputTokens,
        MeasureId::OutputTokens,
        MeasureId::Cost,
        MeasureId::Effort,
    ] {
        assert_eq!(
            summary.pairs[0].candidate_vs_baseline.measures[&id].change,
            Change::Absent
        );
    }
}
