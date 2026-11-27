use std::collections::HashMap;

use super::DashboardInput;
use crate::demo::DemoError;
use crate::events::RunEvent;
use crate::trial::{Outcome, TrialRecord};
use crate::verdict::{Counts, Summary, summarize, validate_grading_identity};

/// Accumulated evidence stays intact; only bounded display copies are sanitized.
#[derive(Debug)]
pub struct DashboardState {
    seed: u64,
    run_id: String,
    scheduled: usize,
    records: Vec<TrialRecord>,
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
            run_id: String::new(),
            scheduled: 0,
            records: Vec::new(),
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
                *self = Self::new(self.seed);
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
                self.current_trial = Some(Self::display_text(&format!(
                    "{} / {} / {} / {} / {trial_index}",
                    Self::display_text(assistant),
                    model
                        .as_deref()
                        .map(Self::display_text)
                        .unwrap_or_else(|| "unspecified".into()),
                    Self::display_text(scenario_id),
                    crate::render::plain::variant_name(*variant),
                )));
                self.checks.clear();
                self.reason = None;
            }
            DashboardInput::Run(RunEvent::TrialFinished { record, .. }) => {
                self.records.push((**record).clone());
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
                self.summary = calculate_summary(&self.run_id, false, &self.records, self.seed)?;
                self.select_pair(self.selected_pair);
            }
            DashboardInput::Run(RunEvent::RunFinished { complete, .. }) => {
                if self.cancelled && *complete {
                    return Err(DemoError::InvalidFixture);
                }
                self.summary = None;
                self.complete = false;
                self.summary =
                    calculate_summary(&self.run_id, *complete, &self.records, self.seed)?;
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
