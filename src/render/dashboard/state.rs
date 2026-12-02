use std::collections::HashMap;
use std::time::Duration;

use super::DashboardInput;
use crate::demo::DemoError;
use crate::events::RunEvent;
use crate::trial::{Outcome, TrialRecord};
use crate::variant::Variant;
use crate::verdict::{Counts, Summary, summarize, validate_grading_identity};

/// Accumulated evidence stays intact; only bounded display copies are sanitized.
#[derive(Debug)]
pub struct DashboardState {
    seed: u64,
    live: bool,
    report: Option<crate::report::RunReport>,
    elapsed: Duration,
    cancelling: bool,
    run_id: String,
    scheduled: usize,
    records: Vec<TrialRecord>,
    variant_counts: [usize; 3],
    summary: Option<Summary>,
    complete: bool,
    skipped: Vec<(String, String)>,
    notices: Vec<String>,
    task_preview: String,
    response_preview: String,
    current_trial: Option<String>,
    checks: Vec<String>,
    reason: Option<String>,
    counts: Counts,
    cancelled: bool,
    finalized: bool,
    selected_pair: usize,
    scroll: usize,
    frozen: bool,
}

impl DashboardState {
    pub fn new(seed: u64) -> Self {
        Self {
            seed,
            live: false,
            report: None,
            elapsed: Duration::ZERO,
            cancelling: false,
            run_id: String::new(),
            scheduled: 0,
            records: Vec::new(),
            variant_counts: [0; 3],
            summary: None,
            complete: false,
            skipped: Vec::new(),
            notices: Vec::new(),
            task_preview: String::new(),
            response_preview: String::new(),
            current_trial: None,
            checks: Vec::new(),
            reason: None,
            counts: Counts::default(),
            cancelled: false,
            finalized: false,
            selected_pair: 0,
            scroll: 0,
            frozen: false,
        }
    }

    pub(super) fn new_live() -> Self {
        Self {
            live: true,
            ..Self::new(0)
        }
    }

    pub(super) fn live(&self) -> bool {
        self.live
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.elapsed
    }

    pub(super) fn cancelling(&self) -> bool {
        self.cancelling
    }

    pub(super) fn refresh(&mut self, elapsed: Duration, cancelling: bool) {
        self.elapsed = elapsed;
        self.cancelling = cancelling && !self.finalized;
    }

    pub fn apply(&mut self, input: &DashboardInput) -> Result<(), DemoError> {
        if (self.cancelled || self.finalized)
            && matches!(
                input,
                DashboardInput::Run(RunEvent::TrialStarted { .. } | RunEvent::TrialFinished { .. })
            )
        {
            return Err(DemoError::InvalidFixture);
        }
        match input {
            DashboardInput::Run(RunEvent::RunStarted { run_id, total }) => {
                let notices = std::mem::take(&mut self.notices);
                let skipped = std::mem::take(&mut self.skipped);
                *self = if self.live {
                    Self {
                        skipped,
                        ..Self::new_live()
                    }
                } else {
                    Self::new(self.seed)
                };
                self.notices = notices;
                self.run_id = run_id.clone();
                self.scheduled = *total;
            }
            DashboardInput::Run(RunEvent::TrialStarted {
                assistant,
                model,
                scenario_id,
                variant,
                trial_index,
                ..
            }) => {
                let variant = crate::render::plain::variant_name(*variant);
                self.current_trial = Some(Self::display_text(&if self.live {
                    let label = match model {
                        Some(model) => format!("{assistant}/{model}"),
                        None => assistant.clone(),
                    };
                    format!(
                        "{} · {} · {variant} · t{trial_index}",
                        Self::display_text(&label),
                        Self::display_text(scenario_id),
                    )
                } else {
                    format!(
                        "{} / {} / {} / {variant} / {trial_index}",
                        Self::display_text(assistant),
                        model
                            .as_deref()
                            .map(Self::display_text)
                            .unwrap_or_else(|| "unspecified".into()),
                        Self::display_text(scenario_id),
                    )
                }));
                if !self.live {
                    self.checks.clear();
                    self.reason = None;
                }
            }
            DashboardInput::Run(RunEvent::TrialFinished { record, .. }) => {
                self.records.push((**record).clone());
                self.variant_counts[variant_slot(record.variant)] += 1;
                self.summary = None;
                self.complete = false;
                self.current_trial = None;
                self.counts.total += 1;
                match record.outcome {
                    Outcome::Pass => self.counts.pass += 1,
                    Outcome::Fail => self.counts.fail += 1,
                    Outcome::Error => self.counts.error += 1,
                    Outcome::Contaminated => self.counts.contaminated += 1,
                }
                self.checks = record
                    .checks
                    .iter()
                    .take(100)
                    .map(|check| {
                        Self::display_text(&format!(
                            "{}: {} — {}",
                            Self::display_text(&check.name),
                            check.status.name(),
                            check
                                .detail
                                .as_deref()
                                .map(Self::display_text)
                                .unwrap_or_default()
                        ))
                    })
                    .collect();
                self.reason = record.error.as_deref().map(Self::display_text);
                if !self.live {
                    self.summary =
                        calculate_summary(&self.run_id, false, &self.records, self.seed)?;
                }
                self.select_pair(self.selected_pair);
            }
            DashboardInput::Run(RunEvent::RunFinished {
                summary,
                complete,
                report,
            }) => {
                if self.live {
                    self.report = report.as_deref().cloned();
                }
                if self.cancelled && *complete {
                    return Err(DemoError::InvalidFixture);
                }
                self.summary = None;
                self.complete = false;
                if self.live {
                    self.counts = summary.counts.clone();
                    self.summary = Some(summary.clone());
                    self.cancelled = !complete;
                } else {
                    self.summary =
                        calculate_summary(&self.run_id, *complete, &self.records, self.seed)?;
                }
                self.complete = *complete;
                self.finalized = true;
                self.current_trial = None;
            }
            DashboardInput::Cancelled => {
                self.cancelled = true;
                self.current_trial = None;
                self.task_preview.clear();
                self.response_preview.clear();
                self.checks.clear();
                self.reason = None;
                self.scroll = 0;
                self.summary = None;
                self.complete = false;
                self.summary = calculate_summary(&self.run_id, false, &self.records, self.seed)?;
            }
            DashboardInput::Skipped {
                scenario_id,
                reason,
            } => {
                if self.skipped.len() == 100 {
                    self.skipped.remove(0);
                }
                self.skipped
                    .push((Self::display_text(scenario_id), Self::display_text(reason)));
            }
            DashboardInput::Preview { task, response } if !self.cancelled => {
                self.task_preview = bounded_text(task, 16 * 1024, 1000);
                self.response_preview = bounded_text(response, 16 * 1024, 1000);
                if !self.frozen {
                    self.scroll = 0;
                }
                self.scroll_by(0);
            }
            DashboardInput::Run(RunEvent::Notice { message }) => {
                if self.notices.len() == 100 {
                    self.notices.remove(0);
                }
                self.notices.push(Self::display_text(message));
            }
            DashboardInput::Run(RunEvent::Coverage { report }) if self.live => {
                self.skipped = report
                    .scenarios
                    .iter()
                    .filter(|scenario| !scenario.eligible)
                    .take(100)
                    .map(|scenario| {
                        (
                            Self::display_text(&scenario.scenario_id),
                            Self::display_text(&scenario.reason),
                        )
                    })
                    .collect();
            }
            DashboardInput::Preview { .. } | DashboardInput::Run(RunEvent::Coverage { .. }) => {}
        }
        Ok(())
    }

    pub fn summary(&self) -> Option<&Summary> {
        self.summary.as_ref()
    }
    pub fn records(&self) -> &[TrialRecord] {
        &self.records
    }
    /// The run's final report, once a live run has finished.
    pub fn report(&self) -> Option<&crate::report::RunReport> {
        self.report.as_ref()
    }
    pub fn run_id(&self) -> &str {
        &self.run_id
    }
    /// Per task, in first-finished order: (passes, finished) for none, baseline and candidate.
    pub fn task_progress(&self) -> Vec<(String, [(usize, usize); 3])> {
        let mut tasks: Vec<(String, [(usize, usize); 3])> = Vec::new();
        for record in &self.records {
            let index = match tasks.iter().position(|(id, _)| *id == record.scenario_id) {
                Some(index) => index,
                None => {
                    tasks.push((record.scenario_id.clone(), [(0, 0); 3]));
                    tasks.len() - 1
                }
            };
            let cell = &mut tasks[index].1[variant_slot(record.variant)];
            cell.1 += 1;
            cell.0 += usize::from(record.outcome == Outcome::Pass);
        }
        tasks
    }
    pub(super) fn variant_count(&self, variant: Variant) -> usize {
        self.variant_counts[variant_slot(variant)]
    }
    pub fn complete(&self) -> bool {
        self.complete
    }
    pub fn scheduled(&self) -> usize {
        self.scheduled
    }
    pub fn skipped(&self) -> &[(String, String)] {
        &self.skipped
    }
    /// Use for every external label obtained from raw records or summaries.
    pub fn display_text(text: &str) -> String {
        bounded_text(text, 1024, 1000)
    }
    pub fn notices(&self) -> &[String] {
        &self.notices
    }
    pub fn task_preview(&self) -> &str {
        &self.task_preview
    }
    pub fn response_preview(&self) -> &str {
        &self.response_preview
    }
    pub fn current_trial(&self) -> Option<&str> {
        self.current_trial.as_deref()
    }
    pub fn checks(&self) -> &[String] {
        &self.checks
    }
    pub fn reason(&self) -> Option<&str> {
        self.reason.as_deref()
    }
    pub fn counts(&self) -> &Counts {
        &self.counts
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }
    pub fn finalized(&self) -> bool {
        self.finalized
    }
    pub fn selected_pair(&self) -> usize {
        self.selected_pair
    }
    pub fn select_pair(&mut self, index: usize) {
        self.selected_pair = index.min(
            self.summary
                .as_ref()
                .map_or(0, |s| s.pairs.len().saturating_sub(1)),
        );
    }
    pub fn scroll(&self) -> usize {
        self.scroll
    }
    pub fn scroll_by(&mut self, delta: isize) {
        let max = self
            .task_preview
            .split('\n')
            .count()
            .max(self.response_preview.split('\n').count())
            .saturating_sub(1);
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
    }
    pub fn frozen(&self) -> bool {
        self.frozen
    }
    /// Freeze preserves manual scroll on subsequent previews, not evidence ingestion.
    pub fn set_frozen(&mut self, frozen: bool) {
        self.frozen = frozen;
    }
}

fn bounded_text(text: &str, bytes: usize, lines: usize) -> String {
    const MARKER: &str = "[truncated]";
    let mut result = String::new();
    let mut line_count = 1;
    let mut truncated = false;
    for ch in text.chars() {
        let token = match ch {
            '\n' => "\n".into(),
            '\t' => "    ".into(),
            c if c.is_control()
                || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}') =>
            {
                format!("\\u{{{:x}}}", c as u32)
            }
            c => c.to_string(),
        };
        if result.len() + token.len() > bytes || (ch == '\n' && line_count == lines) {
            truncated = true;
            break;
        }
        result.push_str(&token);
        if ch == '\n' {
            line_count += 1;
        }
    }
    if truncated {
        while result.len() + MARKER.len() > bytes {
            result.pop();
        }
        result.push_str(MARKER);
    }
    result
}

fn variant_slot(variant: Variant) -> usize {
    match variant {
        Variant::None => 0,
        Variant::Baseline => 1,
        Variant::Candidate => 2,
    }
}

pub(crate) fn calculate_summary(
    run_id: &str,
    complete: bool,
    records: &[TrialRecord],
    seed: u64,
) -> Result<Option<Summary>, DemoError> {
    // Validate the full accumulated slice BEFORE summarize partitions by pair.
    validate_grading_identity(records).map_err(|_| DemoError::Identity)?;
    if records.is_empty() {
        return Ok(None);
    }
    let mut pairs = Vec::new();
    for record in records {
        let pair = (record.assistant.clone(), record.model.clone());
        if !pairs.contains(&pair) {
            pairs.push(pair);
        }
    }
    Ok(Some(summarize(
        run_id,
        complete,
        &pairs,
        records,
        &HashMap::new(),
        &crate::measure::defaults(),
        seed,
        crate::stats::RESAMPLES,
    )))
}

#[cfg(test)]
pub(crate) fn test_record(scenario_id: &str, variant: Variant, outcome: Outcome) -> TrialRecord {
    TrialRecord {
        schema: 2,
        grading_digest: "a".repeat(64),
        grading_elapsed_ms: 0,
        run_id: "live".into(),
        assistant: "mock".into(),
        model: None,
        scenario_id: scenario_id.into(),
        variant,
        trial_index: 0,
        outcome,
        checks: Vec::new(),
        usage: crate::assistant::Usage {
            input_tokens: Some(120),
            output_tokens: Some(40),
            ..Default::default()
        },
        elapsed_ms: 1500,
        truncated: false,
        fingerprints: Vec::new(),
        error: None,
        network: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verdict::Verdict;

    #[test]
    fn live_task_progress_counts_passes_per_task_and_variant() {
        let mut state = DashboardState::new_live();
        state
            .apply(&DashboardInput::Run(RunEvent::RunStarted {
                run_id: "live".into(),
                total: 6,
            }))
            .unwrap();
        for (scenario, variant, outcome) in [
            ("product-search", Variant::None, Outcome::Pass),
            ("product-search", Variant::Baseline, Outcome::Fail),
            ("return-link", Variant::None, Outcome::Fail),
            ("product-search", Variant::None, Outcome::Fail),
        ] {
            state
                .apply(&DashboardInput::Run(RunEvent::TrialFinished {
                    index: 0,
                    record: Box::new(test_record(scenario, variant, outcome)),
                }))
                .unwrap();
        }
        assert_eq!(state.run_id(), "live");
        assert_eq!(
            state.task_progress(),
            vec![
                ("product-search".to_owned(), [(1, 2), (0, 1), (0, 0)]),
                ("return-link".to_owned(), [(0, 1), (0, 0), (0, 0)]),
            ]
        );
    }

    #[test]
    fn live_state_uses_the_runner_summary_and_shows_the_active_trial() {
        let mut state = DashboardState::new_live();
        state
            .apply(&DashboardInput::Run(RunEvent::RunStarted {
                run_id: "live".into(),
                total: 3,
            }))
            .unwrap();
        assert!(state.live());
        state
            .apply(&DashboardInput::Run(RunEvent::TrialStarted {
                index: 0,
                assistant: "mock".into(),
                model: None,
                scenario_id: "fixture".into(),
                variant: Variant::Baseline,
                trial_index: 0,
            }))
            .unwrap();
        let trial = state.current_trial().unwrap();
        assert_eq!(trial, "mock · fixture · baseline · t0");
        assert!(!trial.contains("unspecified"));
        assert!(state.summary().is_none());
        let summary = Summary {
            schema: 1,
            run_id: "live".into(),
            complete: false,
            overall: Verdict::Review,
            pairs: Vec::new(),
            counts: Counts {
                total: 1,
                pass: 1,
                ..Counts::default()
            },
        };
        state
            .apply(&DashboardInput::Run(RunEvent::RunFinished {
                summary,
                complete: false,
                report: None,
            }))
            .unwrap();
        assert_eq!(state.summary().unwrap().counts.total, 1);
        assert_eq!(state.counts().pass, 1);
        assert!(state.current_trial().is_none());
        assert!(state.cancelled());
    }
}
