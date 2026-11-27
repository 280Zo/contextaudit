use std::sync::OnceLock;

use contextaudit::check::CheckStatus;
use contextaudit::demo::BANNER;
use contextaudit::demo::fixtures::{DemoCase, load};
use contextaudit::demo::replay::{ReplayCursor, build};
use contextaudit::events::RunEvent;
use contextaudit::render::dashboard::{DashboardInput, DashboardState, view};
use contextaudit::trial::Outcome;
use contextaudit::variant::Variant;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn lines(state: &DashboardState, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| view::draw(frame, state)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn screen(state: &DashboardState, width: u16, height: u16) -> String {
    lines(state, width, height).join("\n")
}

fn play(case: DemoCase, edit: impl Fn(&mut DashboardInput)) -> DashboardState {
    let mut replay = build(&load(case).unwrap(), 42).unwrap();
    replay.inputs.iter_mut().for_each(edit);
    let mut state = DashboardState::new(42);
    for input in &replay.inputs {
        state.apply(input).unwrap();
    }
    state
}

// Whole-suite states are expensive (statistics run at each trial boundary): compute each once.
fn finished(case: DemoCase) -> &'static DashboardState {
    static CELLS: [OnceLock<DashboardState>; 9] = [const { OnceLock::new() }; 9];
    let index = DemoCase::ALL.iter().position(|c| *c == case).unwrap();
    CELLS[index].get_or_init(|| play(case, |_| {}))
}

fn assert_synthetic_first(state: &DashboardState, width: u16, height: u16) {
    let rows = lines(state, width, height);
    assert!(
        rows[0].starts_with(BANNER),
        "{width}x{height}: {:?}",
        rows[0]
    );
}

// Catches a missing/wrong final verdict, banner, or measure display for the improvement fixture.
#[test]
fn improvement_shows_final_pass_with_candidate_vs_baseline_measures() {
    let state = finished(DemoCase::Improvement);
    for (width, height) in [(80, 24), (120, 40)] {
        let text = screen(state, width, height);
        assert_synthetic_first(state, width, height);
        for expected in [
            "PASS",
            "final",
            "demo-scripted-assistant / demo-scripted-model",
            "Scenario pass rate",
            "Input tokens",
            "1,200",
            "720",
            "-40%",
            "better",
            "Interval",
            "Margin",
            "±5%",
            "36 / 36",
            "12 usable pairs",
        ] {
            assert!(
                text.contains(expected),
                "{width}x{height} {expected}\n{text}"
            );
        }
        assert!(!text.contains("provisional"), "{text}");
    }
}

// Catches fixture-name/case switches: each outcome must come from the computed summary and records.
#[test]
fn every_other_fixture_displays_its_computed_state() {
    struct Want(DemoCase, &'static [&'static str], &'static [&'static str]);
    let cases = [
        Want(
            DemoCase::Regression,
            &["REGRESSION", "final", "pass_rate worse", "worse"],
            &["PASS"],
        ),
        Want(
            DemoCase::Unchanged,
            &["REVIEW", "final", "no measure better", "same"],
            &["PASS", "REGRESSION"],
        ),
        Want(
            DemoCase::Tradeoff,
            &[
                "REVIEW",
                "final",
                "input_tokens better",
                "output_tokens worse",
            ],
            &["PASS", "REGRESSION"],
        ),
        Want(
            DemoCase::InsufficientEvidence,
            &[
                "REVIEW",
                "final",
                "only 9 usable pairs",
                "inconclusive",
                "27 / 27",
            ],
            &["PASS", "REGRESSION"],
        ),
        Want(
            DemoCase::CheckerError,
            &[
                "REVIEW",
                "final",
                "No usable trials",
                "0 usable pairs",
                "error 12",
                "demo-domain: unscored",
                "Synthetic required check unscored",
            ],
            &["PASS", "REGRESSION"],
        ),
        Want(
            DemoCase::Contamination,
            &["REVIEW", "final", "No usable trials", "contaminated 12"],
            &["PASS", "REGRESSION"],
        ),
        Want(
            DemoCase::Cancellation,
            &["REVIEW", "CANCELLED", "incomplete", "24 / 36", "66%"],
            &["PASS", "REGRESSION", "final"],
        ),
        Want(
            DemoCase::UnsupportedCoverage,
            &[
                "NOT RUN",
                "no trials scheduled",
                "no supported qualified coverage",
            ],
            &["PASS", "REVIEW", "REGRESSION", "100%", "final"],
        ),
    ];
    for Want(case, present, absent) in cases {
        let state = finished(case);
        let text = screen(state, 120, 40);
        assert_synthetic_first(state, 120, 40);
        for expected in present {
            assert!(text.contains(expected), "{case:?} {expected}\n{text}");
        }
        for forbidden in absent {
            assert!(!text.contains(forbidden), "{case:?} {forbidden}\n{text}");
        }
        assert!(!text.contains('$'), "{case:?} invented currency\n{text}");
    }
}

// Catches drawing from a canned verdict: forging candidate failures must change the computed display.
#[test]
fn display_follows_calculated_records_not_the_selected_case() {
    let state = play(DemoCase::Improvement, |input| {
        if let DashboardInput::Run(RunEvent::TrialFinished { record, .. }) = input
            && record.variant == Variant::Candidate
        {
            let domain = record
                .checks
                .iter_mut()
                .find(|c| c.name == "demo-domain")
                .unwrap();
            domain.status = CheckStatus::Fail;
            record.outcome = Outcome::Fail;
        }
    });
    let text = screen(&state, 120, 40);
    assert!(text.contains("REGRESSION"), "{text}");
    assert!(!text.contains("PASS"), "{text}");
    // The baseline fails half its trials in this case, so all-failing
    // candidates are 50 points worse.
    assert!(text.contains("-50pp"), "{text}");
}

// Catches a task-only pass display, missing observations, or cost/pricing that nobody reported.
#[test]
fn checks_effort_and_cost_follow_reported_data_only() {
    let text = screen(finished(DemoCase::Improvement), 120, 40);
    for expected in [
        "Check observations",
        "demo-functional: pass",
        "demo-domain: pass",
        "Scripted synthetic observation; no evaluator executed",
        "Effort (turns)",
        "Cost not reported",
        "absent",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    assert!(!text.contains('$') && !text.contains("USD"), "{text}");

    let priced = play(DemoCase::Improvement, |input| {
        if let DashboardInput::Run(RunEvent::TrialFinished { record, .. }) = input {
            record.usage.cost_usd = Some(if record.variant == Variant::Candidate {
                0.20
            } else {
                0.25
            });
        }
    });
    let text = screen(&priced, 120, 40);
    for expected in ["Cost (USD)", "0.2500", "0.2000"] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    assert!(!text.contains("Cost not reported"), "{text}");
}

// Catches treating partial evidence as final, and losing the running-trial indicator.
#[test]
fn in_progress_state_is_provisional_with_live_progress() {
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut state = DashboardState::new(42);
    let mut cursor = ReplayCursor::new(&replay);
    while state.records().len() < 12 {
        assert!(cursor.advance(&mut state).unwrap());
    }
    assert!(cursor.advance(&mut state).unwrap());
    assert!(state.current_trial().is_some());
    for (width, height) in [(120, 40), (80, 24), (40, 12)] {
        let text = screen(&state, width, height);
        for expected in ["REVIEW", "provisional", "12 / 36", "33%"] {
            assert!(
                text.contains(expected),
                "{width}x{height} {expected}\n{text}"
            );
        }
        assert!(!text.contains("final") && !text.contains("PASS"), "{text}");
    }
    let text = screen(&state, 120, 40);
    assert!(text.contains("Running: demo-scripted-assistant"), "{text}");
    assert!(text.contains("only 4 usable pairs"), "{text}");
    assert!(text.contains("none 4/12"), "{text}");
    assert!(text.contains("baseline 4/12"), "{text}");
    assert!(text.contains("candidate 4/12"), "{text}");
}

// Catches panics, lost synthetic labeling, or missing guidance across the supported size ladder.
#[test]
fn sizes_never_panic_and_keep_the_synthetic_label_first() {
    let mut mid_run = DashboardState::new(42);
    let replay = build(&load(DemoCase::Improvement).unwrap(), 42).unwrap();
    let mut cursor = ReplayCursor::new(&replay);
    while mid_run.records().len() < 3 {
        cursor.advance(&mut mid_run).unwrap();
    }
    let states = [
        DashboardState::new(1),
        mid_run,
        play(DemoCase::UnsupportedCoverage, |_| {}),
        play(DemoCase::Contamination, |_| {}),
    ];
    let improvement = finished(DemoCase::Improvement);
    for (width, height) in [
        (0, 0),
        (1, 1),
        (1, 24),
        (3, 2),
        (9, 3),
        (20, 5),
        (40, 12),
        (79, 24),
        (80, 23),
        (80, 24),
        (120, 40),
        (300, 100),
    ] {
        for state in states.iter().chain([improvement]) {
            let rows = lines(state, width, height);
            assert_eq!(rows.len(), usize::from(height));
        }
    }
    assert_eq!(screen(improvement, 1, 1), "M");
    assert!(screen(improvement, 9, 3).starts_with("MOCK DEMO"));
    for state in states.iter().chain([improvement]) {
        for (width, height) in [(40, 12), (80, 24), (120, 40), (300, 100)] {
            assert_synthetic_first(state, width, height);
        }
    }

    let narrow = lines(improvement, 40, 12);
    assert!(narrow[0].starts_with("MOCK DEMO — SYNTHETIC DATA"));
    let narrow_text = narrow.join("\n");
    for expected in ["PASS", "final", "36 / 36", "Resize to 80×24"] {
        assert!(narrow_text.contains(expected), "{expected}\n{narrow_text}");
    }
    let verdict_row = narrow.iter().position(|l| l.contains("PASS")).unwrap();
    assert!(verdict_row > 0, "verdict must come after the banner");

    for (width, height) in [(79, 24), (80, 23)] {
        let text = screen(improvement, width, height);
        assert!(text.contains("Resize to 80×24"), "{width}x{height}\n{text}");
        assert!(text.contains("PASS") && text.contains("36 / 36"), "{text}");
    }
    for (width, height) in [(80, 24), (120, 40)] {
        assert!(!screen(improvement, width, height).contains("Resize to"));
        assert!(screen(improvement, width, height).contains("Check observations"));
    }
}

// Catches PASS/100% for no evidence: no records, scheduled-only, and skipped states.
#[test]
fn zero_records_never_show_pass_or_full_progress() {
    let empty = DashboardState::new(42);
    let mut scheduled = DashboardState::new(42);
    scheduled
        .apply(&DashboardInput::Run(RunEvent::RunStarted {
            run_id: "demo".into(),
            total: 36,
        }))
        .unwrap();
    for (state, expected) in [(&empty, "no trials scheduled"), (&scheduled, "0 / 36")] {
        for (width, height) in [(120, 40), (80, 24), (40, 12)] {
            let text = screen(state, width, height);
            assert!(text.contains("WAITING"), "{text}");
            assert!(text.contains(expected), "{width}x{height}\n{text}");
            for forbidden in ["PASS", "REVIEW", "REGRESSION", "100%", "final"] {
                assert!(!text.contains(forbidden), "{forbidden}\n{text}");
            }
        }
    }
}

// Catches raw control/bidi text from evidence and unbounded preview/scroll behavior.
#[test]
fn hostile_labels_long_unicode_and_extreme_scroll_stay_safe() {
    let state = play(DemoCase::Improvement, |input| match input {
        DashboardInput::Run(RunEvent::TrialStarted {
            assistant, model, ..
        }) => {
            *assistant = "evil\u{1b}[2J".into();
            *model = Some("model\u{202e}\nsecond line".into());
        }
        DashboardInput::Run(RunEvent::TrialFinished { record, .. }) => {
            record.assistant = "evil\u{1b}[2J".into();
            record.model = Some("model\u{202e}\nsecond line".into());
        }
        _ => {}
    });
    assert_eq!(state.records()[0].assistant, "evil\u{1b}[2J");
    for (width, height) in [(120, 40), (80, 24), (40, 12)] {
        let rows = lines(&state, width, height);
        for row in &rows {
            assert!(!row.chars().any(char::is_control), "{row:?}");
            assert!(!row.contains('\u{202e}'), "{row:?}");
        }
        assert_synthetic_first(&state, width, height);
    }
    let text = screen(&state, 120, 40);
    assert!(text.contains("evil\\u{1b}[2J"), "{text}");
    assert!(text.contains("model\\u{202e} second line"), "{text}");

    let mut long = DashboardState::new(42);
    let mut body: String = (0..60)
        .map(|n| format!("row{n:02} {}\n", "雪\u{1b}x".repeat(10)))
        .collect();
    body.push_str("last-line-token");
    long.apply(&DashboardInput::Preview {
        task: body.clone(),
        response: body,
    })
    .unwrap();
    for (width, height) in [(120, 40), (80, 24), (40, 12), (7, 4)] {
        let rows = lines(&long, width, height);
        assert!(rows.iter().all(|r| !r.chars().any(char::is_control)));
    }
    assert!(screen(&long, 120, 40).contains("row00"));
    long.set_frozen(true);
    long.scroll_by(isize::MAX);
    let bottom = screen(&long, 120, 40);
    assert!(bottom.contains("last-line-token"), "{bottom}");
    assert!(!bottom.contains("row00"), "{bottom}");
    long.scroll_by(isize::MIN);
    assert!(screen(&long, 120, 40).contains("row00"));
    long.scroll_by(isize::MAX);
    assert!(screen(&long, 40, 12).contains("last-line-token"));
}
