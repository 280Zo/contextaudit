//! Inert, explicitly synthetic demonstration data; never qualified run evidence.

pub mod export;
pub mod fixtures;
pub mod plain;
pub mod replay;
pub mod web;

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use crate::render::dashboard::terminal;
use fixtures::DemoCase;

#[derive(Debug, Clone)]
pub struct DemoOptions {
    pub case: DemoCase,
    pub seed: u64,
    pub speed: f64,
    pub paused: bool,
    pub plain: bool,
    pub output: Option<PathBuf>,
}

impl DemoOptions {
    pub(crate) fn validate(&self, interactive: bool) -> Result<(), DemoError> {
        if !self.speed.is_finite() || !(0.1..=20.0).contains(&self.speed) {
            return Err(DemoError::Usage(
                "speed must be finite and between 0.1 and 20",
            ));
        }
        if self.paused && (self.plain || !interactive) {
            return Err(DemoError::Usage(
                "--paused requires interactive input and output without --plain",
            ));
        }
        if let Some(path) = &self.output {
            export::validate_path(path)?;
        }
        Ok(())
    }
}

pub fn run(options: DemoOptions) -> Result<(), DemoError> {
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    options.validate(interactive)?;
    let fixture = fixtures::load(options.case)?;
    let replay = replay::build(&fixture, options.seed)?;
    let state = if options.plain || !interactive {
        plain::play(&replay, &mut io::stdout().lock())?
    } else {
        let state = terminal::play(&replay, &options)?;
        // Terminal modes have been restored before any ordinary text or export.
        let status = if state.complete() {
            "complete"
        } else if state.cancelled() {
            "cancelled/incomplete"
        } else {
            "not run/incomplete"
        };
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "{BANNER} | replay {status}: {} / {} trials",
            state.counts().total,
            state.scheduled()
        )?;
        if let Some(summary) = state.summary() {
            writeln!(
                out,
                "{BANNER} | synthetic comparison: {}",
                crate::render::plain::verdict_name(summary.overall)
            )?;
        }
        out.flush()?;
        state
    };
    if let Some(path) = &options.output {
        export::write(path, &replay, &state, &options)?;
    }
    Ok(())
}

pub const BANNER: &str = "MOCK DEMO — SYNTHETIC DATA";

#[derive(Debug, thiserror::Error)]
pub enum DemoError {
    #[error("{0}")]
    Usage(&'static str),
    #[error("invalid synthetic demo fixture")]
    InvalidFixture,
    #[error("synthetic demo grading identity validation failed")]
    Identity,
    #[error("demo I/O failed")]
    Io(#[source] std::io::Error),
    #[error("demo terminal operation failed")]
    Terminal(#[source] std::io::Error),
}

impl From<std::io::Error> for DemoError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
