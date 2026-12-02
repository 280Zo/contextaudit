//! Run artifacts: `trials.jsonl`, `manifest.json` and `summary.json`.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::RunError;
use crate::measure::MeasureId;
use crate::trial::TrialRecord;
use crate::variant::FileEntry;

pub mod compat;

/// Schema version of every artifact file.
pub const SCHEMA: u32 = 2;
pub const TRIALS_FILE: &str = "trials.jsonl";
pub const MANIFEST_FILE: &str = "manifest.json";
pub const SUMMARY_FILE: &str = "summary.json";
pub const REPORT_FILE: &str = "report.md";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub tool_version: String,
    pub created_at: String,
    pub complete: bool,
    pub pack: PackInfo,
    pub variants: Variants,
    pub assistants: Vec<AssistantInfo>,
    pub settings: Settings,
    pub backend: String,
    pub coverage: crate::qualification::CoverageReport,
    pub grading: Vec<GradingIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradingIdentity {
    pub scenario_id: String,
    pub grading_digest: String,
    pub protocol_schema: u32,
    pub checker_image: String,
    /// `repo@sha256:<digest>`, or `name#recipe=sha256:<hash>` for a recipe pin.
    pub candidate_image: String,
    /// The exact image a recipe-pinned candidate image resolved to in this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_image_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackInfo {
    pub name: String,
    pub version: String,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variants {
    pub baseline: VariantInfo,
    pub candidate: VariantInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariantInfo {
    pub source: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssistantInfo {
    pub name: String,
    pub model: Option<String>,
    pub image: String,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub trials: u32,
    pub margins: BTreeMap<MeasureId, f64>,
    pub seed: u64,
    pub resamples: usize,
    pub min_pairs: usize,
}

/// `trials.jsonl`, appended one line per finished trial.
pub struct TrialLog {
    file: File,
    path: PathBuf,
}

impl TrialLog {
    /// Creates `trials.jsonl` in `run_dir`; fails if it already exists.
    pub fn create(run_dir: &Path) -> Result<Self, RunError> {
        let path = run_dir.join(TRIALS_FILE);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io_err("create", &path))?;
        Ok(Self { file, path })
    }

    pub fn append(&mut self, record: &TrialRecord) -> Result<(), RunError> {
        let mut line = trial_line(record).map_err(|source| RunError::Json {
            path: self.path.display().to_string(),
            source,
        })?;
        line.push('\n');
        self.file
            .write_all(line.as_bytes())
            .and_then(|()| self.file.flush())
            .map_err(io_err("write", &self.path))
    }
}

fn trial_line(record: &TrialRecord) -> Result<String, serde_json::Error> {
    serde_json::to_string(record)
}

/// Writes `value` as pretty JSON to `path`, replacing any previous file.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), RunError> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|source| RunError::Json {
        path: path.display().to_string(),
        source,
    })?;
    bytes.push(b'\n');
    std::fs::write(path, bytes).map_err(io_err("write", path))
}

/// Folder in a run that keeps each trial's answer text.
pub const ANSWERS_DIR: &str = "answers";

/// Where a trial's answer is kept, relative to the run folder:
/// `answers/<assistant>[_<model>]/<scenario>/<variant>-t<NNNN>.txt`.
pub fn answer_path(record: &TrialRecord) -> PathBuf {
    // Assistant names and scenario ids are validated when loaded; a model may
    // hold `/` or `:`, so anything but [A-Za-z0-9._-] becomes `_`.
    let safe = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let label = match &record.model {
        Some(model) => format!("{}_{}", safe(&record.assistant), safe(model)),
        None => safe(&record.assistant),
    };
    let variant = match record.variant {
        crate::variant::Variant::None => "none",
        crate::variant::Variant::Baseline => "baseline",
        crate::variant::Variant::Candidate => "candidate",
    };
    Path::new(ANSWERS_DIR)
        .join(label)
        .join(safe(&record.scenario_id))
        .join(format!("{variant}-t{:04}.txt", record.trial_index))
}

/// Saves a trial's answer. Never replaces an existing file.
pub fn write_answer(run_dir: &Path, record: &TrialRecord, text: &str) -> Result<(), RunError> {
    let path = run_dir.join(answer_path(record));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io_err("create", parent))?;
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(io_err("write", &path))
}

pub(crate) fn io_err(op: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> RunError {
    let path = path.display().to_string();
    move |source| RunError::Io { op, path, source }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::Usage;
    use crate::check::{CheckResult, CheckRole, CheckStatus};
    use crate::trial::Outcome;
    use crate::variant::Variant;

    fn record() -> TrialRecord {
        TrialRecord {
            schema: SCHEMA,
            grading_digest: "a".repeat(64),
            grading_elapsed_ms: 0,
            run_id: "20261022T120000Z-ab12".into(),
            assistant: "mock".into(),
            model: None,
            scenario_id: "s1".into(),
            variant: Variant::Candidate,
            trial_index: 1,
            outcome: Outcome::Pass,
            checks: vec![CheckResult {
                name: "c".into(),
                version: "1".into(),
                role: CheckRole::Functional,
                status: CheckStatus::Pass,
                required: true,
                detail: None,
                elapsed_ms: 1,
                image_digest: Some("sha256:test".into()),
                tests_run: Some(2),
            }],
            usage: Usage {
                input_tokens: Some(3),
                cost_usd: Some(0.25),
                ..Usage::default()
            },
            elapsed_ms: 12,
            truncated: false,
            fingerprints: Vec::new(),
            error: Some("cleanup failed: x".into()),
            network: None,
        }
    }

    #[test]
    fn answer_paths_name_assistant_model_scenario_variant_and_trial() {
        let mut r = record();
        assert_eq!(
            answer_path(&r),
            Path::new("answers/mock/s1/candidate-t0001.txt")
        );
        r.model = Some("vendor/model:2.1-x".into());
        r.variant = Variant::None;
        r.trial_index = 12;
        assert_eq!(
            answer_path(&r),
            Path::new("answers/mock_vendor_model_2.1-x/s1/none-t0012.txt")
        );
        // A model can never make the path leave its folder.
        r.model = Some("../..".into());
        let path = answer_path(&r);
        assert_eq!(path, Path::new("answers/mock_.._../s1/none-t0012.txt"));
        assert!(
            path.components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
            "{path:?}"
        );
    }

    #[test]
    fn answers_are_written_once_and_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let r = record();
        write_answer(dir.path(), &r, "first answer").unwrap();
        let path = dir.path().join(answer_path(&r));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first answer");
        assert!(write_answer(dir.path(), &r, "second").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first answer");
    }

    #[test]
    fn trial_record_round_trips_through_jsonl_line() {
        let rec = record();
        let line = trial_line(&rec).unwrap();
        assert!(!line.contains('\n'));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["schema"], 2);
        assert_eq!(value["variant"], "candidate");
        assert_eq!(value["outcome"], "pass");
        assert!(value["model"].is_null());
        let back: TrialRecord = serde_json::from_str(&line).unwrap();
        assert_eq!(back, rec);
    }

    #[test]
    fn trial_log_appends_lines_and_refuses_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut log = TrialLog::create(dir.path()).unwrap();
        log.append(&record()).unwrap();
        log.append(&record()).unwrap();
        let text = std::fs::read_to_string(dir.path().join(TRIALS_FILE)).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(TrialLog::create(dir.path()).is_err());
    }
}
