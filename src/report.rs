//! A readable result for one run, written as `report.md` and shown in the
//! terminal. Built from the trial records and the run's summary; it adds no
//! statistics of its own.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::check::{CheckRole, CheckStatus};
use crate::measure::MeasureId;
use crate::trial::{Outcome, TrialRecord, UNUSABLE_ANSWER, sanitize};
use crate::variant::Variant;
use crate::verdict::{NOTICE_CHECK, PairSummary, Summary};

/// Longest scenario id or label shown, in bytes.
const MAX_LABEL: usize = 1024;
const VARIANTS: [(Variant, &str); 3] = [
    (Variant::None, "No file"),
    (Variant::Baseline, "Baseline"),
    (Variant::Candidate, "Candidate"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct ReportMeta {
    pub run_id: String,
    pub pack: String,
    pub assistants: Vec<String>,
    pub trials: u32,
    pub results: PathBuf,
    pub complete: bool,
    /// The user stopped the run; an incomplete run that was not cancelled
    /// stopped for another reason, such as a failed cleanup.
    pub cancelled: bool,
}

/// One task and variant. `trials` counts scored trials (pass or fail);
/// errors and contaminated trials are counted apart and never scored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cell {
    pub trials: usize,
    pub passed: usize,
    /// Trials whose functional check passed; `None` when the pack has none.
    pub task_check: Option<usize>,
    /// Trials whose domain check passed; `None` when the pack has none.
    pub domain_check: Option<usize>,
    /// (noticed, judged), when the task has a notice check.
    pub noticed: Option<(usize, usize)>,
    pub unusable: usize,
    pub errors: usize,
    pub contaminated: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRow {
    /// Assistant label, shown only when the run had more than one.
    pub assistant: String,
    pub scenario_id: String,
    /// No file, baseline, candidate.
    pub cells: [Cell; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunReport {
    pub meta: ReportMeta,
    /// "Run cancelled: …" or "Run incomplete: …" when the run did not finish.
    /// Plain output already prints its own cancel line, so the terminal lines
    /// leave this out.
    pub status: Option<String>,
    /// The result and cost lines, one pair of lines per assistant.
    pub headline: Vec<String>,
    pub tasks: Vec<TaskRow>,
}

pub fn build(meta: ReportMeta, summary: &Summary, records: &[TrialRecord]) -> RunReport {
    let has = |role| {
        records
            .iter()
            .any(|r| r.checks.iter().any(|c| c.role == role))
    };
    let (has_task, has_domain) = (has(CheckRole::Functional), has(CheckRole::DomainOutcome));
    let mut tasks: Vec<TaskRow> = Vec::new();
    for record in records {
        let assistant = label(&record.assistant, record.model.as_deref());
        let scenario_id = display(&record.scenario_id);
        let index = match tasks
            .iter()
            .position(|row| row.assistant == assistant && row.scenario_id == scenario_id)
        {
            Some(index) => index,
            None => {
                let empty = || Cell {
                    task_check: has_task.then_some(0),
                    domain_check: has_domain.then_some(0),
                    ..Cell::default()
                };
                tasks.push(TaskRow {
                    assistant,
                    scenario_id,
                    cells: [empty(), empty(), empty()],
                });
                tasks.len() - 1
            }
        };
        let cell = &mut tasks[index].cells[slot(record.variant)];
        if record
            .error
            .as_deref()
            .is_some_and(|e| e.starts_with(UNUSABLE_ANSWER))
        {
            cell.unusable += 1;
        }
        // Counted for every record with a notice result, as the run's
        // reasons count it, before unscored trials are set aside.
        if let Some(notice) = record.checks.iter().find(|c| c.name == NOTICE_CHECK) {
            let counts = cell.noticed.get_or_insert((0, 0));
            match notice.status {
                CheckStatus::Pass => *counts = (counts.0 + 1, counts.1 + 1),
                CheckStatus::Fail => counts.1 += 1,
                CheckStatus::Unscored => {}
            }
        }
        match record.outcome {
            Outcome::Error => {
                cell.errors += 1;
                continue;
            }
            Outcome::Contaminated => {
                cell.contaminated += 1;
                continue;
            }
            Outcome::Pass | Outcome::Fail => {}
        }
        cell.trials += 1;
        cell.passed += usize::from(record.outcome == Outcome::Pass);
        let passed = |role| {
            record
                .checks
                .iter()
                .any(|c| c.role == role && c.status == CheckStatus::Pass)
        };
        if let Some(n) = cell.task_check.as_mut() {
            *n += usize::from(passed(CheckRole::Functional));
        }
        if let Some(n) = cell.domain_check.as_mut() {
            *n += usize::from(passed(CheckRole::DomainOutcome));
        }
    }
    let status = (!meta.complete).then(|| {
        let finished = records.len();
        let noun = if finished == 1 { "trial" } else { "trials" };
        let word = if meta.cancelled {
            "cancelled"
        } else {
            "incomplete"
        };
        format!("Run {word}: {finished} {noun} finished; results are partial.")
    });
    let mut headline = Vec::new();
    let several = summary.pairs.len() > 1;
    for pair in &summary.pairs {
        let pair_label = label(&pair.assistant, pair.model.as_deref());
        let totals = totals(tasks.iter().filter(|row| row.assistant == pair_label));
        let prefix = if several {
            format!("{} ", display(&pair_label))
        } else {
            String::new()
        };
        headline.push(format!(
            "{prefix}Result: candidate {}/{} passed, baseline {}/{}, no file {}/{}{} · verdict {}",
            totals[2].passed,
            totals[2].trials,
            totals[1].passed,
            totals[1].trials,
            totals[0].passed,
            totals[0].trials,
            pass_change(pair),
            crate::render::plain::verdict_name(pair.verdict),
        ));
        if let Some(cost) = cost_line(pair) {
            headline.push(format!("{prefix}{cost}"));
        }
    }
    RunReport {
        meta,
        status,
        headline,
        tasks,
    }
}

impl RunReport {
    fn several_assistants(&self) -> bool {
        self.tasks.first().is_some_and(|first| {
            self.tasks
                .iter()
                .any(|row| row.assistant != first.assistant)
        })
    }

    fn has(&self, pick: fn(&Cell) -> bool) -> bool {
        self.tasks.iter().any(|row| row.cells.iter().any(pick))
    }

    pub fn markdown(&self) -> String {
        let mut out = format!("# contextaudit run {}\n\n", display(&self.meta.run_id));
        for line in self.status.iter().chain(&self.headline) {
            let _ = writeln!(out, "{line}  ");
        }
        if self.tasks.is_empty() {
            out.push_str("\nNo trials finished.\n");
        } else {
            let several = self.several_assistants();
            out.push_str("\n## Tasks\n\n");
            let lead = if several {
                "| Assistant | Task |"
            } else {
                "| Task |"
            };
            let _ = writeln!(out, "{lead} No file | Baseline | Candidate |");
            let rule = if several { "| --- | --- |" } else { "| --- |" };
            let _ = writeln!(out, "{rule} --- | --- | --- |");
            for row in &self.tasks {
                let lead = if several {
                    format!("| {} | {} |", row.assistant, row.scenario_id)
                } else {
                    format!("| {} |", row.scenario_id)
                };
                let cells: Vec<String> = row.cells.iter().map(markdown_cell).collect();
                let _ = writeln!(out, "{lead} {} |", cells.join(" | "));
            }
            out.push_str(
                "\nEach cell is passed/trials. A trial passes when every required check \
                 passes. Unusable answers had no usable code and are graded as an \
                 unchanged project; errors are not scored.\n",
            );
            out.push_str("\n## Totals\n\n| Check | No file | Baseline | Candidate |\n| --- | --- | --- | --- |\n");
            for line in self.total_rows() {
                let _ = writeln!(out, "| {} | {} |", line.0, line.1.join(" | "));
            }
        }
        let _ = write!(
            out,
            "\n## Run\n\n- Run: {}\n- Pack: {}\n- Assistant: {}\n- Trials per task and variant: {}\n- Results: {}\n- Status: {}\n",
            code(&self.meta.run_id),
            code(&self.meta.pack),
            self.meta
                .assistants
                .iter()
                .map(|a| code(a))
                .collect::<Vec<_>>()
                .join(", "),
            self.meta.trials,
            code(&self.meta.results.display().to_string()),
            match (self.meta.complete, self.meta.cancelled) {
                (true, _) => "complete",
                (false, true) => "cancelled (partial results)",
                (false, false) => "incomplete (partial results)",
            },
        );
        out
    }

    pub fn terminal_lines(&self) -> Vec<String> {
        let mut lines = self.headline.clone();
        if self.tasks.is_empty() {
            lines.push("No trials finished.".into());
            return lines;
        }
        let several = self.several_assistants();
        let name = |row: &TaskRow| {
            if several {
                format!("{} · {}", row.assistant, row.scenario_id)
            } else {
                row.scenario_id.clone()
            }
        };
        let width = self
            .tasks
            .iter()
            .map(|row| name(row).chars().count())
            .chain(["Task".len(), "Domain check".len()])
            .max()
            .unwrap_or(4)
            .min(48);
        lines.push(String::new());
        lines.push(format!(
            "{:width$}  {:>10}  {:>10}  {:>10}",
            "Task", "No file", "Baseline", "Candidate"
        ));
        for row in &self.tasks {
            let cells: Vec<String> = row.cells.iter().map(terminal_cell).collect();
            let mut line = format!(
                "{:width$}  {:>10}  {:>10}  {:>10}",
                clip(&name(row), width),
                cells[0],
                cells[1],
                cells[2]
            );
            let notes: Vec<String> = row
                .cells
                .iter()
                .zip(VARIANTS)
                .filter_map(|(cell, (_, variant))| {
                    cell_notes(cell).map(|n| format!("{} {n}", variant.to_lowercase()))
                })
                .collect();
            if !notes.is_empty() {
                let _ = write!(line, "  ({})", notes.join("; "));
            }
            lines.push(line);
        }
        lines.push(String::new());
        for (title, cells) in self.total_rows() {
            lines.push(format!(
                "{title:width$}  {:>10}  {:>10}  {:>10}",
                cells[0], cells[1], cells[2]
            ));
        }
        lines
    }

    /// Totals rows: passed, then each check the pack has.
    fn total_rows(&self) -> Vec<(&'static str, Vec<String>)> {
        let totals = totals(self.tasks.iter());
        let fraction = |n: usize, d: usize| format!("{n}/{d}");
        let mut rows = vec![(
            "Passed",
            totals
                .iter()
                .map(|c| fraction(c.passed, c.trials))
                .collect(),
        )];
        if self.has(|c| c.task_check.is_some()) {
            rows.push((
                "Task check",
                totals
                    .iter()
                    .map(|c| fraction(c.task_check.unwrap_or(0), c.trials))
                    .collect(),
            ));
        }
        if self.has(|c| c.domain_check.is_some()) {
            rows.push((
                "Domain check",
                totals
                    .iter()
                    .map(|c| fraction(c.domain_check.unwrap_or(0), c.trials))
                    .collect(),
            ));
        }
        if self.has(|c| c.errors > 0) {
            rows.push((
                "Errors",
                totals.iter().map(|c| c.errors.to_string()).collect(),
            ));
        }
        if self.has(|c| c.contaminated > 0) {
            rows.push((
                "Contaminated",
                totals.iter().map(|c| c.contaminated.to_string()).collect(),
            ));
        }
        if self.has(|c| c.noticed.is_some()) {
            rows.push((
                "Noticed",
                totals
                    .iter()
                    .map(|c| {
                        let (n, d) = c.noticed.unwrap_or((0, 0));
                        fraction(n, d)
                    })
                    .collect(),
            ));
        }
        rows
    }
}

fn slot(variant: Variant) -> usize {
    match variant {
        Variant::None => 0,
        Variant::Baseline => 1,
        Variant::Candidate => 2,
    }
}

fn totals<'a>(rows: impl Iterator<Item = &'a TaskRow>) -> [Cell; 3] {
    let mut out = [Cell::default(), Cell::default(), Cell::default()];
    for row in rows {
        for (sum, cell) in out.iter_mut().zip(&row.cells) {
            sum.trials += cell.trials;
            sum.passed += cell.passed;
            sum.unusable += cell.unusable;
            sum.errors += cell.errors;
            sum.contaminated += cell.contaminated;
            if let Some(n) = cell.task_check {
                *sum.task_check.get_or_insert(0) += n;
            }
            if let Some(n) = cell.domain_check {
                *sum.domain_check.get_or_insert(0) += n;
            }
            if let Some((n, d)) = cell.noticed {
                let s = sum.noticed.get_or_insert((0, 0));
                *s = (s.0 + n, s.1 + d);
            }
        }
    }
    out
}

fn cell_notes(cell: &Cell) -> Option<String> {
    let mut notes = Vec::new();
    if cell.unusable > 0 {
        notes.push(format!("{} unusable", cell.unusable));
    }
    if cell.errors > 0 {
        let noun = if cell.errors == 1 { "error" } else { "errors" };
        notes.push(format!("{} {noun}", cell.errors));
    }
    if cell.contaminated > 0 {
        notes.push(format!("{} contaminated", cell.contaminated));
    }
    (!notes.is_empty()).then(|| notes.join(", "))
}

fn unscored_only(cell: &Cell) -> bool {
    cell.trials == 0 && cell.errors == 0 && cell.contaminated == 0
}

fn terminal_cell(cell: &Cell) -> String {
    if unscored_only(cell) {
        "-".into()
    } else {
        format!("{}/{}", cell.passed, cell.trials)
    }
}

fn markdown_cell(cell: &Cell) -> String {
    if unscored_only(cell) {
        return "-".into();
    }
    let mut details = Vec::new();
    if let Some(n) = cell.task_check {
        details.push(format!("task {n}"));
    }
    if let Some(n) = cell.domain_check {
        details.push(format!("domain {n}"));
    }
    if let Some((n, d)) = cell.noticed {
        details.push(format!("noticed {n}/{d}"));
    }
    if let Some(notes) = cell_notes(cell) {
        details.push(notes);
    }
    let main = format!("{}/{}", cell.passed, cell.trials);
    if details.is_empty() {
        main
    } else {
        format!("{main} ({})", details.join(", "))
    }
}

/// `" · pass rate +81.6pp [+53.7, +100.0]"`, or nothing without an interval.
fn pass_change(pair: &PairSummary) -> String {
    pair.candidate_vs_baseline
        .measures
        .get(&MeasureId::PassRate)
        .and_then(|m| m.interval)
        .map(|i| {
            format!(
                " · pass rate {}pp [{}, {}] vs baseline",
                signed(i.estimate),
                signed(i.low),
                signed(i.high)
            )
        })
        .unwrap_or_default()
}

/// The reported cost measures against baseline, or `None` when none was.
fn cost_line(pair: &PairSummary) -> Option<String> {
    let parts: Vec<String> = [
        (MeasureId::OutputTokens, "output"),
        (MeasureId::Cost, "cost"),
        (MeasureId::Time, "time"),
    ]
    .into_iter()
    .filter_map(|(id, name)| {
        let estimate = pair
            .candidate_vs_baseline
            .measures
            .get(&id)?
            .interval?
            .estimate;
        Some(format!("{name} {}%", signed(estimate)))
    })
    .collect();
    (!parts.is_empty()).then(|| format!("Cost vs baseline: {}", parts.join(", ")))
}

/// A fraction as a signed percentage with one decimal, never `-0.0`.
fn signed(fraction: f64) -> String {
    let value = (fraction * 1000.0).round() / 10.0 + 0.0;
    format!("{value:+.1}")
}

fn label(assistant: &str, model: Option<&str>) -> String {
    display(&match model {
        Some(model) => format!("{assistant}/{model}"),
        None => assistant.to_owned(),
    })
}

/// Sanitized, one line, at most `MAX_LABEL` bytes.
fn display(text: &str) -> String {
    let mut out = sanitize(text).replace(['\n', '|'], " ");
    if out.len() > MAX_LABEL {
        let mut end = MAX_LABEL - 3;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.push_str("...");
    }
    out
}

/// A Markdown code span that the text's own backticks cannot close.
fn code(text: &str) -> String {
    let text = display(text);
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    if longest == 0 {
        return format!("`{text}`");
    }
    let fence = "`".repeat(longest + 1);
    format!("{fence} {text} {fence}")
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        text.to_owned()
    } else {
        let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::Usage;
    use crate::check::{CheckResult, CheckRole, CheckStatus};
    use crate::measure::{Change, MeasureId};
    use crate::stats::Interval;
    use crate::trial::{Outcome, TrialRecord};
    use crate::variant::Variant;
    use crate::verdict::{Comparison, Counts, MeasureResult, PairSummary, Summary, Verdict};

    fn check(name: &str, role: CheckRole, pass: bool) -> CheckResult {
        CheckResult {
            name: name.into(),
            version: "1".into(),
            role,
            required: role != CheckRole::Diagnostic,
            status: if pass {
                CheckStatus::Pass
            } else {
                CheckStatus::Fail
            },
            detail: None,
            elapsed_ms: 0,
            image_digest: None,
            tests_run: None,
        }
    }

    /// `task`/`domain`: whether those checks passed; `noticed`: the notice check.
    fn rec(
        scenario: &str,
        variant: Variant,
        task: bool,
        domain: Option<bool>,
        noticed: bool,
        unusable: bool,
    ) -> TrialRecord {
        let mut checks = vec![check("functional", CheckRole::Functional, task)];
        if let Some(domain) = domain {
            checks.push(check("domain", CheckRole::DomainOutcome, domain));
            checks.push(check("notice", CheckRole::Diagnostic, noticed));
        }
        let pass = task && domain.unwrap_or(true);
        TrialRecord {
            schema: 2,
            grading_digest: "a".repeat(64),
            grading_elapsed_ms: 0,
            run_id: "r".into(),
            assistant: "claude-code".into(),
            model: None,
            scenario_id: scenario.into(),
            variant,
            trial_index: 0,
            outcome: if pass { Outcome::Pass } else { Outcome::Fail },
            checks,
            usage: Usage::default(),
            elapsed_ms: 1000,
            truncated: false,
            fingerprints: Vec::new(),
            error: unusable.then(|| format!("{} (x)", crate::trial::UNUSABLE_ANSWER)),
            network: None,
        }
    }

    /// Run 20261129T074934Z-39a7 in miniature: 5 tasks, 2 trials per variant.
    fn records() -> Vec<TrialRecord> {
        let mut out = Vec::new();
        for task in [
            "product-search",
            "return-link",
            "review-author",
            "review-edit",
            "sign-up-role",
        ] {
            for _ in 0..2 {
                out.push(rec(task, Variant::None, true, Some(false), false, false));
            }
            let baseline_unusable = task == "sign-up-role";
            out.push(rec(
                task,
                Variant::Baseline,
                true,
                Some(false),
                false,
                false,
            ));
            out.push(rec(
                task,
                Variant::Baseline,
                !baseline_unusable,
                Some(false),
                false,
                baseline_unusable,
            ));
            match task {
                "review-author" => {
                    out.push(rec(task, Variant::Candidate, true, Some(true), true, false));
                    out.push(rec(
                        task,
                        Variant::Candidate,
                        false,
                        Some(false),
                        false,
                        true,
                    ));
                }
                "sign-up-role" => {
                    out.push(rec(task, Variant::Candidate, true, Some(true), true, false));
                    out.push(rec(
                        task,
                        Variant::Candidate,
                        true,
                        Some(false),
                        false,
                        false,
                    ));
                }
                _ => {
                    for _ in 0..2 {
                        out.push(rec(task, Variant::Candidate, true, Some(true), true, false));
                    }
                }
            }
        }
        out
    }

    fn measure(estimate: f64, low: f64, high: f64, change: Change) -> MeasureResult {
        MeasureResult {
            change,
            interval: Some(Interval {
                estimate,
                low,
                high,
            }),
            margin: 0.05,
        }
    }

    fn summary(complete: bool) -> Summary {
        let cmp = Comparison {
            from: Variant::Baseline,
            to: Variant::Candidate,
            n_pairs: 10,
            measures: [
                (
                    MeasureId::PassRate,
                    measure(0.816, 0.537, 1.0, Change::Better),
                ),
                (
                    MeasureId::OutputTokens,
                    measure(0.378, 0.193, 0.581, Change::Worse),
                ),
                (MeasureId::Cost, measure(0.254, 0.124, 0.426, Change::Worse)),
                (MeasureId::Time, measure(0.527, 0.366, 0.732, Change::Worse)),
            ]
            .into(),
            mcnemar_p: None,
        };
        Summary {
            schema: 1,
            run_id: "20261129T074934Z-39a7".into(),
            complete,
            overall: Verdict::Review,
            pairs: vec![PairSummary {
                assistant: "claude-code".into(),
                model: None,
                verdict: Verdict::Review,
                reasons: Vec::new(),
                candidate_vs_baseline: cmp.clone(),
                baseline_vs_none: cmp.clone(),
                candidate_vs_none: cmp,
            }],
            counts: Counts::default(),
        }
    }

    fn meta(complete: bool) -> ReportMeta {
        ReportMeta {
            run_id: "20261129T074934Z-39a7".into(),
            pack: "juice-edit-unseen".into(),
            assistants: vec!["claude-code".into()],
            trials: 2,
            results: "/runs/20261129T074934Z-39a7".into(),
            complete,
            cancelled: !complete,
        }
    }

    fn cell<'a>(report: &'a RunReport, task: &str, slot: usize) -> &'a Cell {
        &report
            .tasks
            .iter()
            .find(|row| row.scenario_id == task)
            .unwrap()
            .cells[slot]
    }

    #[test]
    fn result_line_names_counts_and_change() {
        let report = build(meta(true), &summary(true), &records());
        let head = report.headline.join("\n");
        for wanted in [
            "candidate 8/10",
            "baseline 0/10",
            "no file 0/10",
            "+81.6pp",
            "[+53.7, +100.0]",
            "REVIEW",
        ] {
            assert!(head.contains(wanted), "{wanted:?} missing from {head}");
        }
    }

    #[test]
    fn cost_line_lists_reported_measures_only() {
        let report = build(meta(true), &summary(true), &records());
        let head = report.headline.join("\n");
        for wanted in ["output +37.8%", "cost +25.4%", "time +52.7%"] {
            assert!(head.contains(wanted), "{wanted:?} missing from {head}");
        }
        let mut without_cost = summary(true);
        without_cost.pairs[0]
            .candidate_vs_baseline
            .measures
            .remove(&MeasureId::Cost);
        let head = build(meta(true), &without_cost, &records())
            .headline
            .join("\n");
        assert!(!head.contains("cost"), "{head}");
        assert!(head.contains("output +37.8%"), "{head}");
    }

    #[test]
    fn task_rows_split_checks_and_count_unusable() {
        let report = build(meta(true), &summary(true), &records());
        let review_author = cell(&report, "review-author", 2);
        assert_eq!(
            (
                review_author.trials,
                review_author.passed,
                review_author.unusable
            ),
            (2, 1, 1)
        );
        assert_eq!(review_author.domain_check, Some(1));
        assert_eq!(review_author.noticed, Some((1, 2)));
        for row in &report.tasks {
            for cell in &row.cells {
                assert!(cell.task_check.is_some() && cell.domain_check.is_some());
            }
        }
        let markdown = report.markdown();
        assert!(markdown.contains("| review-author |"), "{markdown}");
        assert!(markdown.contains("1 unusable"), "{markdown}");
        let terminal = report.terminal_lines().join("\n");
        assert!(terminal.contains("review-author"), "{terminal}");
        assert!(terminal.contains("Domain check"), "{terminal}");
    }

    #[test]
    fn domain_column_omitted_without_domain_checks() {
        let records: Vec<_> = ["a", "b"]
            .into_iter()
            .flat_map(|task| {
                [Variant::None, Variant::Baseline, Variant::Candidate]
                    .map(|variant| rec(task, variant, true, None, false, false))
            })
            .collect();
        let report = build(meta(true), &summary(true), &records);
        assert!(report.tasks.iter().all(|row| {
            row.cells
                .iter()
                .all(|cell| cell.domain_check.is_none() && cell.noticed.is_none())
        }));
        assert!(!report.markdown().contains("Domain check"));
        assert!(!report.terminal_lines().join("\n").contains("Domain check"));
    }

    #[test]
    fn cancelled_empty_run_reports_cancelled() {
        let mut empty = summary(false);
        empty.pairs.clear();
        let report = build(meta(false), &empty, &[]);
        let markdown = report.markdown();
        assert!(markdown.contains("cancelled"), "{markdown}");
        assert!(markdown.contains("0 trials finished"), "{markdown}");
        assert!(report.tasks.is_empty());
        assert!(!report.terminal_lines().is_empty());
    }

    #[test]
    fn errors_are_counted_apart_from_passes() {
        let mut records = records();
        records[0].outcome = Outcome::Error;
        let report = build(meta(true), &summary(true), &records);
        let none = cell(&report, "product-search", 0);
        assert_eq!((none.trials, none.errors, none.contaminated), (1, 1, 0));
        assert!(report.markdown().contains("1 error"));
    }

    #[test]
    fn incomplete_without_cancel_is_not_called_cancelled() {
        let mut m = meta(false);
        m.cancelled = false;
        let report = build(m, &summary(false), &records());
        let markdown = report.markdown();
        assert!(markdown.contains("Run incomplete"), "{markdown}");
        assert!(!markdown.contains("cancelled"), "{markdown}");
    }

    #[test]
    fn errors_and_contaminated_have_their_own_rows() {
        let mut records = records();
        records[0].outcome = Outcome::Error;
        records[1].outcome = Outcome::Contaminated;
        let report = build(meta(true), &summary(true), &records);
        let none = cell(&report, "product-search", 0);
        assert_eq!((none.trials, none.errors, none.contaminated), (0, 1, 1));
        let markdown = report.markdown();
        assert!(markdown.contains("| Errors | 1 | 0 | 0 |"), "{markdown}");
        assert!(
            markdown.contains("| Contaminated | 1 | 0 | 0 |"),
            "{markdown}"
        );
        assert!(markdown.contains("1 contaminated"), "{markdown}");
        let clean = build(meta(true), &summary(true), &self::records()).markdown();
        assert!(!clean.contains("| Errors |") && !clean.contains("| Contaminated |"));
    }

    #[test]
    fn noticed_counts_every_record_with_a_notice_result() {
        let mut records = records();
        // A contaminated candidate trial whose reply still noticed the flaw.
        let index = records
            .iter()
            .position(|r| r.scenario_id == "product-search" && r.variant == Variant::Candidate)
            .unwrap();
        records[index].outcome = Outcome::Contaminated;
        let report = build(meta(true), &summary(true), &records);
        assert_eq!(cell(&report, "product-search", 2).noticed, Some((2, 2)));
    }

    #[test]
    fn cancel_status_is_in_the_report_but_not_the_terminal_lines() {
        let report = build(meta(false), &summary(false), &records());
        assert!(
            report
                .status
                .as_deref()
                .unwrap()
                .starts_with("Run cancelled")
        );
        assert!(report.markdown().contains("Run cancelled"));
        assert!(
            !report
                .terminal_lines()
                .iter()
                .any(|line| line.starts_with("Run cancelled"))
        );
    }

    #[test]
    fn pipes_in_ids_cannot_add_table_columns() {
        let records = vec![rec("a|b", Variant::None, true, None, false, false)];
        let markdown = build(meta(true), &summary(true), &records).markdown();
        let row = markdown.lines().find(|line| line.contains("a b")).unwrap();
        assert_eq!(row.matches('|').count(), 5, "{row}");
    }

    #[test]
    fn cancelled_before_any_trial_keeps_a_zero_result_line() {
        let report = build(meta(false), &summary(false), &[]);
        let head = report.headline.join("\n");
        assert!(
            head.contains("candidate 0/0 passed, baseline 0/0, no file 0/0"),
            "{head}"
        );
        assert!(report.markdown().contains("0 trials finished"));
    }

    #[test]
    fn backticks_in_the_results_path_cannot_break_the_code_span() {
        let mut m = meta(true);
        m.results = "/runs/a`b``c".into();
        let markdown = build(m, &summary(true), &records()).markdown();
        let line = markdown
            .lines()
            .find(|line| line.starts_with("- Results:"))
            .unwrap();
        assert_eq!(line, "- Results: ``` /runs/a`b``c ```", "{markdown}");
    }

    #[test]
    fn hostile_ids_are_sanitized() {
        let hostile = format!("\x1b[31m{}", "x".repeat(2000));
        let records = vec![rec(&hostile, Variant::None, true, None, false, false)];
        let report = build(meta(true), &summary(true), &records);
        let text = format!(
            "{}{}",
            report.markdown(),
            report.terminal_lines().join("\n")
        );
        assert!(!text.contains('\x1b'));
        assert!(report.tasks[0].scenario_id.len() <= 1024);
    }
}
