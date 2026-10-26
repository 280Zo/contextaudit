//! Append-only synthetic playback, without terminal modes, clocks, or artifacts.
use std::io::Write;

use super::replay::{DemoReplay, ReplayCursor};
use super::{BANNER, DemoError};
use crate::events::RunEvent;
use crate::render::dashboard::{DashboardInput, DashboardState};

pub fn play(replay: &DemoReplay, out: &mut dyn Write) -> Result<DashboardState, DemoError> {
    let mut labeled = LabeledWriter {
        inner: out,
        line_start: true,
    };
    let out: &mut dyn Write = &mut labeled;
    let mut state = DashboardState::new(replay.seed());
    let mut cursor = ReplayCursor::new(replay);
    while cursor.advance(&mut state)? {
        match &replay.inputs[cursor.position() - 1] {
            DashboardInput::Run(RunEvent::RunStarted { .. }) => {
                writeln!(out, "scheduled: {}", state.scheduled())?
            }
            DashboardInput::Run(RunEvent::Notice { .. }) => {
                if let Some(notice) = state.notices().last() {
                    writeln!(out, "{notice}")?;
                }
            }
            DashboardInput::Preview { .. } => writeln!(
                out,
                "task:\n{}\nresponse:\n{}",
                state.task_preview(),
                state.response_preview()
            )?,
            DashboardInput::Skipped { .. } => {
                if let Some((id, reason)) = state.skipped().last() {
                    writeln!(out, "skipped {id}: {reason}")?;
                }
            }
            DashboardInput::Run(RunEvent::TrialStarted { .. }) => {
                if let Some(current) = state.current_trial() {
                    writeln!(out, "trial: {current}")?;
                }
            }
            DashboardInput::Run(RunEvent::TrialFinished { .. }) => {
                for check in state.checks() {
                    writeln!(out, "{check}")?;
                }
                if let Some(reason) = state.reason() {
                    writeln!(out, "error: {reason}")?;
                }
                write_summary(&state, out)?;
            }
            DashboardInput::Cancelled | DashboardInput::Run(RunEvent::RunFinished { .. }) => {
                write_summary(&state, out)?
            }
            DashboardInput::Run(RunEvent::Coverage { .. }) => {
                writeln!(out, "synthetic coverage notice")?
            }
        }
        writeln!(out)?;
    }
    out.flush()?;
    Ok(state)
}

/// Label even source blank lines; no line can be mistaken for real run output.
struct LabeledWriter<'a> {
    inner: &'a mut dyn Write,
    line_start: bool,
}

impl Write for LabeledWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            if self.line_start {
                self.inner.write_all(BANNER.as_bytes())?;
                self.inner.write_all(b" | ")?;
            }
            self.inner.write_all(part)?;
            self.line_start = part.last() == Some(&b'\n');
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn write_summary(state: &DashboardState, out: &mut dyn Write) -> Result<(), DemoError> {
    let phase = if state.complete() {
        "final"
    } else if state.cancelled() || state.finalized() {
        "incomplete"
    } else {
        "provisional"
    };
    writeln!(
        out,
        "{phase}: {} finished / {} scheduled",
        state.counts().total,
        state.scheduled()
    )?;
    if let Some(summary) = state.summary() {
        writeln!(out, "comparison: {:?}", summary.overall)?;
        for pair in &summary.pairs {
            writeln!(
                out,
                "{} / {}: {:?}",
                DashboardState::display_text(&pair.assistant),
                pair.model
                    .as_deref()
                    .map(DashboardState::display_text)
                    .unwrap_or_else(|| "unspecified".into()),
                pair.verdict
            )?;
            for reason in &pair.reasons {
                writeln!(out, "reason: {}", DashboardState::display_text(reason))?;
            }
            for comparison in [
                &pair.candidate_vs_baseline,
                &pair.baseline_vs_none,
                &pair.candidate_vs_none,
            ] {
                writeln!(
                    out,
                    "{:?} vs {:?}: {} usable pairs",
                    comparison.to, comparison.from, comparison.n_pairs
                )?;
                for (id, measure) in &comparison.measures {
                    write!(out, "{}: {:?}", id.as_str(), measure.change)?;
                    if let Some(interval) = &measure.interval {
                        write!(out, " {interval:?}")?;
                    }
                    if measure.change == crate::measure::Change::Absent {
                        write!(out, " (absent)")?;
                    }
                    writeln!(out)?;
                }
            }
        }
    } else {
        writeln!(out, "no summary available")?;
    }
    Ok(())
}
