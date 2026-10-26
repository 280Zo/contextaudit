use context_yield::demo::fixtures::{DemoCase, load};
use context_yield::demo::replay::ReplayCursor;
use context_yield::demo::replay::build;
use context_yield::demo::{BANNER, plain};
use context_yield::events::RunEvent;
use context_yield::render::dashboard::{DashboardInput, DashboardState};

// Catches delayed-only calculation: finished evidence must be provisional immediately.
#[test]
fn finished_trial_updates_provisional_summary() {
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut state = DashboardState::new(42);
    for input in &replay.inputs {
        state.apply(input).unwrap();
        if matches!(input, DashboardInput::Run(RunEvent::TrialFinished { .. })) {
            let summary = state
                .summary()
                .expect("finished evidence needs a provisional summary");
            assert_eq!(summary.counts.total, 1);
            assert!(!summary.complete);
            assert!(!state.complete());
            return;
        }
    }
    panic!("missing trial");
}

// Catches multi-event stepping, non-determinism, and cancellation manufacturing records.
#[test]
fn cursor_steps_once_and_cancels_without_completion() {
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut cursor = ReplayCursor::new(&replay);
    let mut state = DashboardState::new(42);
    assert!(cursor.advance(&mut state).unwrap());
    assert_eq!(cursor.position(), 1);
    assert_eq!(state.scheduled(), 0);
    while state.records().is_empty() {
        cursor.advance(&mut state).unwrap();
    }
    cursor.advance(&mut state).unwrap(); // next trial starts
    assert!(state.current_trial().is_some());
    cursor.cancel(&mut state).unwrap();
    assert_eq!(state.records().len(), 1);
    assert_eq!(state.counts().total, 1);
    assert!(state.cancelled());
    assert!(!state.complete());
    assert!(!state.summary().unwrap().complete);
    assert!(state.current_trial().is_none());
    assert!(state.response_preview().is_empty());
    assert!(state.checks().is_empty());
    assert!(!cursor.advance(&mut state).unwrap());
    for input in &replay.inputs {
        if matches!(
            input,
            DashboardInput::Run(
                RunEvent::TrialStarted { .. }
                    | RunEvent::TrialFinished { .. }
                    | RunEvent::RunFinished { complete: true, .. }
            )
        ) {
            assert!(state.apply(input).is_err());
        }
    }
    for case in [
        DemoCase::Improvement,
        DemoCase::Cancellation,
        DemoCase::CheckerError,
    ] {
        let replay = build(&load(case).unwrap(), 42).unwrap();
        let mut stepped = DashboardState::new(42);
        let mut cursor = ReplayCursor::new(&replay);
        while cursor.advance(&mut stepped).unwrap() {}
        assert_eq!(cursor.position(), replay.inputs.len());
        let mut bytes = Vec::new();
        let plain = plain::play(&replay, &mut bytes).unwrap();
        assert_eq!(plain.summary(), stepped.summary());
        assert_eq!(plain.counts(), stepped.counts());
        assert_eq!(plain.records(), stepped.records());
        assert_eq!(plain.complete(), case != DemoCase::Cancellation);
        if case == DemoCase::CheckerError {
            assert_eq!(
                plain.summary().unwrap().pairs[0]
                    .candidate_vs_baseline
                    .n_pairs,
                0
            );
            assert_eq!(plain.counts().error, 12);
        }
    }
}

// Catches unsafe terminal controls, newline stripping, invalid byte truncation and unbounded logs.
#[test]
fn display_is_safe_bounded_and_controls_preserve_summary() {
    let mut state = DashboardState::new(42);
    let text = "first\n\t雪\u{1b}]0;evil\u{7}\u{202e}";
    state
        .apply(&DashboardInput::Preview {
            task: text.into(),
            response: text.into(),
        })
        .unwrap();
    assert_eq!(
        state.task_preview(),
        "first\n    雪\\u{1b}]0;evil\\u{7}\\u{202e}"
    );
    assert_eq!(state.response_preview(), state.task_preview());
    state.set_frozen(true);
    state.scroll_by(isize::MAX);
    assert_eq!(state.scroll(), 1);
    assert!(state.frozen());
    state.scroll_by(isize::MIN);
    assert_eq!(state.scroll(), 0);
    for text in ["雪".repeat(20_000), "line\n".repeat(2000)] {
        state
            .apply(&DashboardInput::Preview {
                task: text.clone(),
                response: text,
            })
            .unwrap();
        assert!(state.response_preview().len() <= 16 * 1024);
        assert!(state.response_preview().split('\n').count() <= 1000);
        assert!(state.response_preview().ends_with("[truncated]"));
    }
    for _ in 0..150 {
        state
            .apply(&DashboardInput::Skipped {
                scenario_id: text.into(),
                reason: "雪\u{1b}".repeat(2000),
            })
            .unwrap();
        state
            .apply(&DashboardInput::Run(RunEvent::Notice {
                message: "\u{7}".repeat(2000),
            }))
            .unwrap();
    }
    assert_eq!(state.skipped().len(), 100);
    assert_eq!(state.notices().len(), 100);
    for (_, reason) in state.skipped() {
        assert!(reason.len() <= 1024);
        assert!(!reason.contains('\u{1b}'));
    }
    for notice in state.notices() {
        assert!(notice.len() <= 1024);
        assert!(!notice.contains('\u{7}'));
    }
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    for input in &replay.inputs {
        state.apply(input).unwrap();
    }
    let original = state.summary().unwrap().clone();
    state.select_pair(usize::MAX);
    assert_eq!(state.selected_pair(), 0);
    state.scroll_by(1);
    state.set_frozen(false);
    state
        .apply(&DashboardInput::Preview {
            task: text.into(),
            response: text.into(),
        })
        .unwrap();
    assert_eq!(&original, state.summary().unwrap());
}

// Catches trusting canned summaries or partitioning identity validation by assistant/model.
#[test]
fn conflicts_fail_immediately_and_cannot_finalize_complete() {
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut state = DashboardState::new(42);
    for input in &replay.inputs {
        if let DashboardInput::Run(RunEvent::RunFinished { .. }) = input {
            let mut record = state.records()[0].clone();
            record.assistant = "second".into();
            record.model = Some("other".into());
            record.checks[0].version = "conflict".into();
            assert!(matches!(
                state.apply(&DashboardInput::Run(RunEvent::TrialFinished {
                    index: 36,
                    record: Box::new(record),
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
    panic!("missing finalization");
}

// Catches using fail+unscored evidence, or trusting a forged scored outcome.
#[test]
fn fail_plus_unscored_is_excluded_and_forged_scored_claim_rejected() {
    use context_yield::check::CheckStatus;
    use context_yield::trial::Outcome;
    use context_yield::variant::Variant;

    let replay = build(&load(DemoCase::CheckerError).unwrap(), 42).unwrap();
    for forged in [false, true] {
        let mut state = DashboardState::new(42);
        for mut input in replay.inputs.clone() {
            if let DashboardInput::Run(RunEvent::TrialFinished { record, .. }) = &mut input
                && record.variant == Variant::Candidate
            {
                record.checks[0].status = CheckStatus::Fail;
                if forged {
                    record.outcome = Outcome::Fail;
                }
            }
            if forged
                && matches!(&input, DashboardInput::Run(RunEvent::TrialFinished { record, .. }) if record.variant == Variant::Candidate)
            {
                assert!(matches!(
                    state.apply(&input),
                    Err(context_yield::demo::DemoError::Identity)
                ));
                assert_eq!(state.records().len(), 3); // first bad finished trial
                assert!(state.summary().is_none());
                assert!(!state.complete());
                assert!(matches!(
                    state.apply(replay.inputs.last().unwrap()),
                    Err(context_yield::demo::DemoError::Identity)
                ));
                break;
            } else {
                state.apply(&input).unwrap();
            }
        }
        if forged {
            assert!(state.summary().is_none());
            assert!(!state.complete());
        } else {
            let summary = state.summary().unwrap();
            assert_eq!(state.counts().error, 12);
            assert_eq!(summary.pairs[0].candidate_vs_baseline.n_pairs, 0);
            assert_eq!(summary.pairs[0].candidate_vs_none.n_pairs, 0);
            assert_eq!(summary.pairs[0].baseline_vs_none.n_pairs, 12);
            assert_eq!(summary.overall, context_yield::verdict::Verdict::Review);
        }
    }
}

// Catches raw error/label leakage and output that silently drops write failures.
#[test]
fn plain_output_is_append_only_synthetic_safe_and_reports_io_errors() {
    let mut replay = build(&load(DemoCase::CheckerError).unwrap(), 42).unwrap();
    for input in &mut replay.inputs {
        match input {
            DashboardInput::Run(RunEvent::TrialStarted {
                assistant,
                model,
                scenario_id,
                ..
            }) => {
                *assistant = "evil\u{1b}".into();
                *model = Some("model\u{202e}".into());
                *scenario_id = "task\u{7}".into();
            }
            DashboardInput::Run(RunEvent::TrialFinished { record, .. }) => {
                record.assistant = "evil\u{1b}".into();
                record.model = Some("model\u{202e}".into());
                record.error = Some("error\u{1b}".into());
                record.checks[0].detail = Some("detail\u{7}".into());
                record.usage.cost_usd = None;
            }
            DashboardInput::Preview { task, response } => {
                *task = "injected-a\n\n\ninjected-b".into();
                *response = "\ninjected-c\n".into();
            }
            _ => {}
        }
    }
    let mut output = Vec::new();
    let state = plain::play(&replay, &mut output).unwrap();
    assert_eq!(state.records()[0].assistant, "evil\u{1b}"); // evidence remains raw
    let output = String::from_utf8(output).unwrap();
    assert!(!output.contains(['\u{1b}', '\u{7}', '\u{202e}', '\r']));
    assert!(output.contains("provisional"));
    assert!(output.contains("final"));
    assert!(output.contains("absent"));
    assert!(output.contains("error\\u{1b}"));
    let prefix = format!("{BANNER} | ");
    assert!(output.lines().count() > 20);
    for line in output.lines() {
        assert!(line.starts_with(&prefix), "unlabeled line: {line:?}");
    }
    assert!(output.lines().any(|line| line == prefix));
    assert!(
        output
            .lines()
            .any(|line| line == format!("{prefix}injected-b"))
    );
    assert!(output.ends_with('\n'));
    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    assert!(matches!(
        plain::play(&replay, &mut Broken),
        Err(context_yield::demo::DemoError::Io(_))
    ));
    for (case, label) in [
        (DemoCase::Cancellation, "incomplete"),
        (DemoCase::UnsupportedCoverage, "skipped"),
    ] {
        let replay = build(&load(case).unwrap(), 42).unwrap();
        let mut output = Vec::new();
        plain::play(&replay, &mut output).unwrap();
        assert!(String::from_utf8(output).unwrap().contains(label));
    }
}
