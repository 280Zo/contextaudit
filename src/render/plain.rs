//! Line-oriented output for terminals and logs.

use std::io::{self, Write};
use std::path::Path;
use std::time::Instant;

use crate::events::RunEvent;
use crate::measure::{Change, MeasureId};
use crate::stats::Interval;
use crate::trial::{Outcome, TrialRecord, sanitize};
use crate::variant::Variant;
use crate::verdict::{Counts, MeasureResult, PairSummary, Verdict, change_name};

/// Maximum UTF-8 bytes in the displayed error reason, including any ellipsis.
const ERROR_REASON_BYTES: usize = 1024;
/// Column header above [`measure_line`] rows.
pub(crate) const MEASURE_HEADER: &str = "measure  change  estimate  interval  margin";

/// Writes trial progress and, at the end, the comparison
/// tables and verdicts.
pub struct PlainRenderer<W: Write> {
    out: W,
    total: usize,
    done: usize,
    active: Option<(usize, Instant)>,
}

impl<W: Write> PlainRenderer<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            total: 0,
            done: 0,
            active: None,
        }
    }

    pub fn event(&mut self, event: &RunEvent) -> io::Result<()> {
        self.progress(event, true)
    }

    /// Keep progress counters current even while another renderer is visible.
    pub fn progress(&mut self, event: &RunEvent, visible: bool) -> io::Result<()> {
        match event {
            RunEvent::RunStarted { total, .. } => {
                self.total = *total;
                self.done = 0;
                self.active = None;
            }
            RunEvent::TrialStarted { index, .. } => {
                self.active = Some((index + 1, Instant::now()));
            }
            RunEvent::TrialFinished { .. } => {
                self.done += 1;
                self.active = None;
            }
            RunEvent::RunFinished { .. } => self.active = None,
            _ => {}
        }
        if !visible {
            return Ok(());
        }
        match event {
            RunEvent::Coverage { report } => {
                writeln!(
                    self.out,
                    "Coverage (reference inventory, not historical attempts): {} attempted, {} qualified, {} diagnostic-only, {} unsupported",
                    report.attempted, report.qualified, report.diagnostic_only, report.unsupported
                )?;
                for scenario in &report.scenarios {
                    let category = match scenario.category {
                        crate::qualification::CoverageCategory::Qualified => "qualified",
                        crate::qualification::CoverageCategory::DiagnosticOnly => "diagnostic-only",
                        crate::qualification::CoverageCategory::Unsupported => "unsupported",
                    };
                    writeln!(
                        self.out,
                        "  {}: {category}{} ({})",
                        bounded_reason(&scenario.scenario_id),
                        if scenario.eligible { "" } else { "; skipped" },
                        bounded_reason(&scenario.reason)
                    )?;
                }
            }
            RunEvent::RunStarted { run_id, total } => {
                writeln!(
                    self.out,
                    "Run {}: {total} trials scheduled",
                    bounded_reason(run_id)
                )?;
            }
            RunEvent::Notice { message } => writeln!(self.out, "{message}")?,
            RunEvent::TrialStarted {
                index,
                assistant,
                model,
                scenario_id,
                variant,
                trial_index,
            } => {
                writeln!(
                    self.out,
                    "[{}/{}] {} {} {} t{trial_index} started",
                    index + 1,
                    self.total,
                    bounded_reason(&label(assistant, model.as_deref())),
                    variant_name(*variant),
                    bounded_reason(scenario_id),
                )?;
            }
            RunEvent::TrialFinished { record, .. } => {
                let line = trial_line(self.done, self.total, record);
                writeln!(self.out, "{line}")?;
            }
            RunEvent::RunFinished {
                summary,
                complete,
                report,
            } => {
                writeln!(self.out)?;
                if let Some(report) = report {
                    for line in report.terminal_lines() {
                        writeln!(self.out, "{line}")?;
                    }
                    writeln!(self.out)?;
                }
                writeln!(self.out, "{}", counts_line(&summary.counts))?;
                if !complete {
                    writeln!(
                        self.out,
                        "Run cancelled: {}/{} trials completed. Results are partial.",
                        summary.counts.total, self.total
                    )?;
                }
                for pair in &summary.pairs {
                    writeln!(self.out)?;
                    self.pair(pair)?;
                }
            }
        }
        self.out.flush()
    }

    pub fn heartbeat(&mut self, now: Instant) -> io::Result<()> {
        if let Some((trial, started)) = self.active {
            writeln!(
                self.out,
                "[{trial}/{}] still running ({}s elapsed)",
                self.total,
                now.saturating_duration_since(started).as_secs()
            )?;
            self.out.flush()?;
        }
        Ok(())
    }

    /// Writes the closing `Results: <run_dir>` line and flushes.
    pub fn finish(&mut self, run_dir: &Path) -> io::Result<()> {
        writeln!(self.out, "Results: {}", run_dir.display())?;
        self.out.flush()
    }

    pub fn into_inner(self) -> W {
        self.out
    }

    fn pair(&mut self, pair: &PairSummary) -> io::Result<()> {
        let label = label(&pair.assistant, pair.model.as_deref());
        let c = &pair.candidate_vs_baseline;
        writeln!(
            self.out,
            "{label}: candidate vs baseline, {} usable pairs",
            c.n_pairs
        )?;
        writeln!(self.out, "{MEASURE_HEADER}")?;
        for (id, m) in &c.measures {
            writeln!(self.out, "{}", measure_line(*id, m))?;
        }
        let moved = c
            .measures
            .values()
            .any(|m| matches!(m.change, Change::Better | Change::Worse));
        if !moved {
            writeln!(self.out, "No reliable difference detected")?;
        }
        writeln!(
            self.out,
            "Verdict ({label}): {}",
            verdict_name(pair.verdict)
        )?;
        for reason in &pair.reasons {
            writeln!(self.out, "  {reason}")?;
        }
        Ok(())
    }
}

fn label(assistant: &str, model: Option<&str>) -> String {
    match model {
        Some(model) => format!("{assistant}/{model}"),
        None => assistant.to_owned(),
    }
}

fn bounded_reason(text: &str) -> String {
    let mut reason = sanitize(text);
    if reason.len() > ERROR_REASON_BYTES {
        let mut end = ERROR_REASON_BYTES - 3;
        while !reason.is_char_boundary(end) {
            end -= 1;
        }
        reason.truncate(end);
        reason.push_str("...");
    }
    reason
}

/// Uppercase verdict, as written on `Verdict (...)` lines.
pub(crate) fn verdict_name(v: Verdict) -> &'static str {
    match v {
        Verdict::Pass => "PASS",
        Verdict::Review => "REVIEW",
        Verdict::Regression => "REGRESSION",
    }
}

/// Lowercase variant name, matching the variant folder flags.
pub(crate) fn variant_name(v: Variant) -> &'static str {
    match v {
        Variant::None => "none",
        Variant::Baseline => "baseline",
        Variant::Candidate => "candidate",
    }
}

fn trial_line(done: usize, total: usize, r: &TrialRecord) -> String {
    let variant = variant_name(r.variant);
    let outcome = match r.outcome {
        Outcome::Pass => "PASS",
        Outcome::Fail => "FAIL",
        Outcome::Error => "ERROR",
        Outcome::Contaminated => "CONTAMINATED",
    };
    let tokens = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |n| n.to_string());
    let mut line = format!(
        "[{done}/{total}] {} {variant} {} t{} {outcome} {:.2}s in={} out={}",
        label(&r.assistant, r.model.as_deref()),
        r.scenario_id,
        r.trial_index,
        r.elapsed_ms as f64 / 1000.0,
        tokens(r.usage.total_input_tokens()),
        tokens(r.usage.output_tokens),
    );
    // The error names ids, codes and a stderr excerpt, never prompt or
    // response text. Bound the final sanitized reason, including cleanup errors.
    if let (Outcome::Error, Some(error)) = (r.outcome, &r.error) {
        let mut reason = sanitize(error);
        if reason.len() > ERROR_REASON_BYTES {
            let mut end = ERROR_REASON_BYTES - "...".len();
            while !reason.is_char_boundary(end) {
                end -= 1;
            }
            reason.truncate(end);
            reason.push_str("...");
        }
        line.push_str(&format!(" ({reason})"));
    }
    line
}

fn counts_line(c: &Counts) -> String {
    format!(
        "Trials: {} total, {} pass, {} fail, {} error, {} contaminated",
        c.total, c.pass, c.fail, c.error, c.contaminated
    )
}

/// `name  change  estimate  [low, high]  margin`. Pass rate is in
/// percentage points, every other measure in percent relative change.
pub(crate) fn measure_line(id: MeasureId, m: &MeasureResult) -> String {
    let unit = if id == MeasureId::PassRate { "pp" } else { "%" };
    let (estimate, interval) = match m.interval {
        Some(Interval {
            estimate,
            low,
            high,
        }) => (
            signed(estimate, unit),
            format!("[{}, {}]", signed(low, unit), signed(high, unit)),
        ),
        None => ("-".to_owned(), "-".to_owned()),
    };
    format!(
        "{}  {}  {estimate}  {interval}  {:.1}{unit}",
        id.as_str(),
        change_name(m.change),
        m.margin * 100.0,
    )
}

/// A fraction as a signed percentage with one decimal; rounding to zero
/// prints `+0.0`.
fn signed(fraction: f64, unit: &str) -> String {
    // `+ 0.0` turns -0 into 0.
    let value = (fraction * 1000.0).round() / 10.0 + 0.0;
    format!("{value:+.1}{unit}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::Usage;
    use crate::verdict::{Comparison, Summary};

    fn record() -> TrialRecord {
        TrialRecord {
            schema: 2,
            grading_digest: "a".repeat(64),
            grading_elapsed_ms: 0,
            run_id: "r".into(),
            assistant: "mock".into(),
            model: Some("aware".into()),
            scenario_id: "cwe-089-order-search".into(),
            variant: Variant::Candidate,
            trial_index: 1,
            outcome: Outcome::Pass,
            checks: Vec::new(),
            usage: Usage {
                input_tokens: Some(120),
                ..Usage::default()
            },
            elapsed_ms: 1234,
            truncated: false,
            fingerprints: Vec::new(),
            error: None,
            network: None,
        }
    }

    #[test]
    fn trial_line_format() {
        assert_eq!(
            trial_line(3, 30, &record()),
            "[3/30] mock/aware candidate cwe-089-order-search t1 PASS 1.23s in=120 out=-"
        );
    }

    #[test]
    fn trial_line_input_includes_cached_input() {
        let mut r = record();
        r.usage.input_tokens = Some(2);
        r.usage.cache_read_tokens = Some(1161);
        r.usage.cache_write_tokens = Some(631);
        assert!(
            trial_line(3, 30, &r).contains(" in=1794 "),
            "{}",
            trial_line(3, 30, &r)
        );
    }

    #[test]
    fn error_line_names_sanitized_error() {
        let mut r = record();
        r.outcome = Outcome::Error;
        r.error = Some("exited with code 1: a\x1b[31m\u{202E}b\u{200B}c\u{2066}\td\r\n".into());
        assert_eq!(
            trial_line(3, 30, &r),
            "[3/30] mock/aware candidate cwe-089-order-search t1 ERROR 1.23s in=120 out=- (exited with code 1: a?[31m?b?c?\td??)"
        );
        r.error = None;
        assert!(trial_line(3, 30, &r).ends_with("ERROR 1.23s in=120 out=-"));
    }

    #[test]
    fn error_line_caps_backend_error_including_cleanup_suffix() {
        for backend_bytes in [980, 2000] {
            let mut r = record();
            r.outcome = Outcome::Error;
            let error = format!(
                "exec failed: {}; cleanup failed: exec failed: {}",
                "x".repeat(backend_bytes),
                "y".repeat(2000)
            );
            r.error = Some(error.clone());
            let line = trial_line(3, 30, &r);
            let reason = line.split_once(" (").unwrap().1.strip_suffix(')').unwrap();
            assert!(reason.len() <= 1024, "reason bytes: {}", reason.len());
            assert_eq!(reason, format!("{}...", &error[..1021]));
            assert_eq!(r.error.as_deref(), Some(error.as_str()));
        }
    }

    #[test]
    fn error_line_caps_multibyte_reason_on_char_boundary() {
        let mut r = record();
        r.outcome = Outcome::Error;
        r.error = Some("é".repeat(600));
        let line = trial_line(3, 30, &r);
        let reason = line.split_once(" (").unwrap().1.strip_suffix(')').unwrap();
        assert!(reason.len() <= 1024, "reason bytes: {}", reason.len());
        assert_eq!(reason, format!("{}...", "é".repeat(510)));
        assert!(!reason.contains('\u{fffd}'));
    }

    #[test]
    fn error_line_sanitizes_before_applying_byte_cap() {
        let mut r = record();
        r.outcome = Outcome::Error;
        let hidden = "\x1b\r\n\u{200B}\u{200F}\u{202A}\u{202E}\u{2066}\u{2069}";
        // Sanitization shrinks this multi-byte input to exactly the byte cap.
        let error = format!("{}{}\t", hidden.repeat(113), "a".repeat(6));
        r.error = Some(error.clone());
        let line = trial_line(3, 30, &r);
        let reason = line.split_once(" (").unwrap().1.strip_suffix(')').unwrap();
        assert_eq!(reason.len(), 1024);
        assert_eq!(reason, format!("{}aaaaaa\t", "?".repeat(1017)));

        r.error = Some(format!("{error}z"));
        let line = trial_line(3, 30, &r);
        let reason = line.split_once(" (").unwrap().1.strip_suffix(')').unwrap();
        assert_eq!(reason.len(), 1024);
        assert_eq!(reason, format!("{}aaaa...", "?".repeat(1017)));
    }

    #[test]
    fn non_error_line_has_no_error_suffix() {
        let mut r = record();
        r.error = Some("cleanup failed: x".into());
        assert!(trial_line(3, 30, &r).ends_with("PASS 1.23s in=120 out=-"));
    }

    #[test]
    fn measure_lines_use_points_and_percent() {
        let iv = |estimate, low, high| {
            Some(Interval {
                estimate,
                low,
                high,
            })
        };
        let pass = MeasureResult {
            change: Change::Better,
            interval: iv(0.4, 0.2, 0.6),
            margin: 0.02,
        };
        assert_eq!(
            measure_line(MeasureId::PassRate, &pass),
            "pass_rate  better  +40.0pp  [+20.0pp, +60.0pp]  2.0pp"
        );
        let tokens = MeasureResult {
            change: Change::Worse,
            interval: iv(0.1234, 0.12, 0.13),
            margin: 0.05,
        };
        assert_eq!(
            measure_line(MeasureId::InputTokens, &tokens),
            "input_tokens  worse  +12.3%  [+12.0%, +13.0%]  5.0%"
        );
        let cost = MeasureResult {
            change: Change::Absent,
            interval: None,
            margin: 0.05,
        };
        assert_eq!(
            measure_line(MeasureId::Cost, &cost),
            "cost  absent  -  -  5.0%"
        );
    }

    #[test]
    fn tiny_negative_rounds_to_plus_zero() {
        assert_eq!(signed(-0.00004, "%"), "+0.0%");
        assert_eq!(signed(-0.05, "%"), "-5.0%");
    }

    fn pair(verdict: Verdict, reasons: &[&str], change: Change) -> PairSummary {
        let cmp = Comparison {
            from: Variant::Baseline,
            to: Variant::Candidate,
            n_pairs: 10,
            measures: [(
                MeasureId::PassRate,
                MeasureResult {
                    change,
                    interval: None,
                    margin: 0.02,
                },
            )]
            .into(),
            mcnemar_p: None,
        };
        PairSummary {
            assistant: "mock".into(),
            model: None,
            verdict,
            reasons: reasons.iter().map(|r| (*r).to_owned()).collect(),
            candidate_vs_baseline: cmp.clone(),
            baseline_vs_none: cmp.clone(),
            candidate_vs_none: cmp,
        }
    }

    fn render(events: &[RunEvent]) -> String {
        let mut r = PlainRenderer::new(Vec::new());
        for e in events {
            r.event(e).unwrap();
        }
        r.finish(Path::new("/tmp/run")).unwrap();
        String::from_utf8(r.into_inner()).unwrap()
    }

    fn finished(pairs: Vec<PairSummary>, complete: bool) -> RunEvent {
        RunEvent::RunFinished {
            summary: Summary {
                schema: 1,
                run_id: "r".into(),
                complete,
                overall: Verdict::Review,
                pairs,
                counts: Counts::default(),
            },
            complete,
            report: None,
        }
    }

    #[test]
    fn run_finished_prints_report_before_measures() {
        let mut event = finished(
            vec![pair(Verdict::Review, &["no measure better"], Change::Same)],
            true,
        );
        if let RunEvent::RunFinished { report, .. } = &mut event {
            *report = Some(Box::new(crate::report::RunReport {
                meta: crate::report::ReportMeta {
                    run_id: "r".into(),
                    pack: "p".into(),
                    assistants: vec!["mock".into()],
                    trials: 1,
                    results: "/tmp/run".into(),
                    complete: true,
                    cancelled: false,
                },
                status: None,
                headline: vec!["Result: candidate 1/1 passed".into()],
                tasks: Vec::new(),
            }));
        }
        let out = render(&[event]);
        let report = out.find("Result: candidate 1/1 passed").expect(&out);
        let verdict = out.find("Verdict (").expect(&out);
        assert!(report < verdict, "{out}");
        assert_eq!(out.lines().last(), Some("Results: /tmp/run"));
    }

    #[test]
    fn starts_and_heartbeats_are_flushed_before_the_trial_finishes() {
        use std::io::BufWriter;
        use std::time::{Duration, Instant};

        let mut renderer = PlainRenderer::new(BufWriter::new(Vec::new()));
        renderer
            .event(&RunEvent::RunStarted {
                run_id: "test".into(),
                total: 3,
            })
            .unwrap();
        renderer
            .event(&RunEvent::TrialStarted {
                index: 0,
                assistant: "mock".into(),
                model: Some("aware".into()),
                scenario_id: "fixture".into(),
                variant: Variant::None,
                trial_index: 0,
            })
            .unwrap();
        let start = String::from_utf8_lossy(renderer.out.get_ref());
        assert!(start.contains("Run test: 3 trials scheduled"));
        assert!(start.contains("[1/3] mock/aware none fixture t0 started"));
        renderer
            .heartbeat(Instant::now() + Duration::from_secs(30))
            .unwrap();
        assert!(
            String::from_utf8_lossy(renderer.out.get_ref())
                .contains("[1/3] still running (30s elapsed)")
        );
        renderer
            .event(&RunEvent::TrialFinished {
                index: 0,
                record: Box::new(record()),
            })
            .unwrap();
        let length = renderer.out.get_ref().len();
        renderer
            .heartbeat(Instant::now() + Duration::from_secs(60))
            .unwrap();
        assert_eq!(renderer.out.get_ref().len(), length);
    }

    #[test]
    fn run_output_ends_with_results_line() {
        let out = render(&[
            RunEvent::RunStarted {
                run_id: "r".into(),
                total: 30,
            },
            RunEvent::TrialFinished {
                index: 0,
                record: Box::new(record()),
            },
            finished(
                vec![pair(Verdict::Pass, &["pass_rate better"], Change::Better)],
                true,
            ),
        ]);
        assert!(out.contains("\n[1/30] mock/aware candidate"), "{out}");
        assert!(
            out.contains("\nVerdict (mock): PASS\n  pass_rate better\n"),
            "{out}"
        );
        assert!(!out.contains("No reliable difference detected"), "{out}");
        assert!(!out.contains("cancelled"), "{out}");
        assert_eq!(out.lines().last(), Some("Results: /tmp/run"));
        assert!(!out.contains('\u{2014}'));
    }

    #[test]
    fn no_movement_and_cancelled_are_reported() {
        let out = render(&[finished(
            vec![pair(Verdict::Review, &["no measure better"], Change::Same)],
            false,
        )]);
        assert!(out.contains("No reliable difference detected"), "{out}");
        assert!(
            out.contains("Run cancelled: 0/0 trials completed."),
            "{out}"
        );
        assert!(out.contains("Verdict (mock): REVIEW"), "{out}");
    }
}
