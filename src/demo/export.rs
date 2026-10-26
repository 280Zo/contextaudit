//! Demo-only envelopes. Never use the measured-run artifact writers here.
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

use serde::Serialize;

use super::replay::DemoReplay;
use super::{BANNER, DemoError, DemoOptions};
use crate::render::dashboard::DashboardState;
use crate::trial::TrialRecord;
use crate::verdict::Summary;

pub fn validate_path(path: &Path) -> Result<(), DemoError> {
    let valid = path
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|name| {
            name.starts_with("demo-")
                && name.ends_with(".json")
                && name.len() > 10
                && name.len() <= 255
                && !name.chars().any(char::is_control)
        });
    if valid {
        Ok(())
    } else {
        Err(DemoError::Usage(
            "output must be a new demo-<name>.json file",
        ))
    }
}

#[derive(Serialize)]
struct Settings {
    seed: u64,
    speed: f64,
    paused: bool,
    plain: bool,
}

#[derive(Serialize)]
struct FileDigest<'a> {
    path: &'a str,
    sha256: &'a str,
}

#[derive(Serialize)]
struct Envelope<'a> {
    kind: &'static str,
    schema: u32,
    synthetic: bool,
    warning: &'static str,
    case: super::fixtures::DemoCase,
    settings: Settings,
    fixture_sha256: &'a str,
    fixture_files: Vec<FileDigest<'a>>,
    complete: bool,
    cancelled: bool,
    skipped: &'a [(String, String)],
    synthetic_records: &'a [TrialRecord],
    summary: Option<&'a Summary>,
}

pub fn write(
    path: &Path,
    replay: &DemoReplay,
    state: &DashboardState,
    options: &DemoOptions,
) -> Result<(), DemoError> {
    validate_path(path)?;
    options.validate(true)?;
    if replay.case() != options.case || replay.seed() != options.seed {
        return Err(DemoError::InvalidFixture);
    }
    let envelope = Envelope {
        kind: "context-yield-demo",
        schema: 1,
        synthetic: true,
        warning: BANNER,
        case: replay.case(),
        settings: Settings {
            seed: options.seed,
            speed: options.speed,
            paused: options.paused,
            plain: options.plain,
        },
        fixture_sha256: replay.fixture_sha256(),
        fixture_files: replay
            .fixture_files()
            .iter()
            .map(|f| FileDigest {
                path: f.path(),
                sha256: f.sha256(),
            })
            .collect(),
        complete: state.complete(),
        cancelled: state.cancelled(),
        skipped: state.skipped(),
        synthetic_records: state.records(),
        summary: state.summary(),
    };
    let bytes = serde_json::to_vec_pretty(&envelope).map_err(|_| DemoError::InvalidFixture)?;
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    let mut file = open.open(path)?;
    file.write_all(&bytes)?;
    file.write_all(b"\n")?;
    file.flush()?;
    Ok(())
}
