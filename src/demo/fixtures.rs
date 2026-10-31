//! Embedded original examples. Context text is data, never installed or parsed.

use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::DemoError;
use crate::check::CheckRole;
use crate::verdict::Verdict;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DemoCase {
    Improvement,
    Regression,
    Unchanged,
    Tradeoff,
    InsufficientEvidence,
    CheckerError,
    Contamination,
    UnsupportedCoverage,
    Cancellation,
}

impl DemoCase {
    pub const ALL: [Self; 9] = [
        Self::Improvement,
        Self::Regression,
        Self::Unchanged,
        Self::Tradeoff,
        Self::InsufficientEvidence,
        Self::CheckerError,
        Self::Contamination,
        Self::UnsupportedCoverage,
        Self::Cancellation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Improvement => "improvement",
            Self::Regression => "regression",
            Self::Unchanged => "unchanged",
            Self::Tradeoff => "tradeoff",
            Self::InsufficientEvidence => "insufficient-evidence",
            Self::CheckerError => "checker-error",
            Self::Contamination => "contamination",
            Self::UnsupportedCoverage => "unsupported-coverage",
            Self::Cancellation => "cancellation",
        }
    }
}

#[derive(Debug, Clone)]
pub struct FixtureFile {
    path: &'static str,
    bytes: &'static [u8],
    sha256: String,
}

impl FixtureFile {
    fn new(path: &'static str, bytes: &'static [u8]) -> Self {
        Self {
            path,
            bytes,
            sha256: hex(&Sha256::digest(bytes)),
        }
    }
    pub fn path(&self) -> &str {
        self.path
    }
    pub fn bytes(&self) -> &[u8] {
        self.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CaseData {
    pub intended_context_name: String,
    pub planned_repeats: u32,
    pub repeats: u32,
    pub expected: Option<Verdict>,
    pub skipped_reason: Option<String>,
    #[serde(default)]
    pub candidate: CandidateObservation,
    #[serde(default)]
    pub baseline: BaselineObservation,
}

/// Scripted baseline behavior. By default the baseline passes every check.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct BaselineObservation {
    /// The baseline fails its domain check on odd-numbered trials.
    pub domain_alternates: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct CandidateObservation {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub domain_fail: bool,
    pub domain_unscored: bool,
    pub functional_alternates: bool,
    pub contaminated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Observations {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub elapsed_ms: u64,
    pub turns: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Grading {
    pub scenario_id: String,
    pub assistant: String,
    pub model: String,
    pub checks: Vec<CheckIdentity>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckIdentity {
    pub name: String,
    pub version: String,
    pub role: CheckRole,
    pub required: bool,
    pub image_digest: String,
    pub tests_run: u32,
}

#[derive(Debug, Clone)]
pub struct DemoFixture {
    case: DemoCase,
    files: Vec<FixtureFile>,
    task: &'static str,
    response: &'static str,
    grading_digest: String,
    pub(crate) data: CaseData,
    pub(crate) observations: Observations,
    pub(crate) grading: Grading,
}

impl DemoFixture {
    pub fn case(&self) -> DemoCase {
        self.case
    }
    pub fn files(&self) -> &[FixtureFile] {
        &self.files
    }
    pub fn task(&self) -> &str {
        self.task
    }
    pub fn response(&self) -> &str {
        self.response
    }
    pub fn grading_digest(&self) -> &str {
        &self.grading_digest
    }
    /// Test metadata only; replay and state never consult this assertion.
    pub fn expected_verdict(&self) -> Option<Verdict> {
        self.data.expected
    }
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, DemoError> {
    let text = std::str::from_utf8(bytes).map_err(|_| DemoError::InvalidFixture)?;
    toml::from_str(text).map_err(|_| DemoError::InvalidFixture)
}

pub fn load(case: DemoCase) -> Result<DemoFixture, DemoError> {
    macro_rules! case_files {
        ($name:literal) => {
            [
                FixtureFile::new(
                    concat!($name, "/case.toml"),
                    include_bytes!(concat!("../../tests/fixtures/demo/", $name, "/case.toml")),
                ),
                FixtureFile::new(
                    concat!($name, "/baseline/context.txt"),
                    include_bytes!(concat!(
                        "../../tests/fixtures/demo/",
                        $name,
                        "/baseline/context.txt"
                    )),
                ),
                FixtureFile::new(
                    concat!($name, "/candidate/context.txt"),
                    include_bytes!(concat!(
                        "../../tests/fixtures/demo/",
                        $name,
                        "/candidate/context.txt"
                    )),
                ),
            ]
        };
    }
    let selected = match case {
        DemoCase::Improvement => case_files!("improvement"),
        DemoCase::Regression => case_files!("regression"),
        DemoCase::Unchanged => case_files!("unchanged"),
        DemoCase::Tradeoff => case_files!("tradeoff"),
        DemoCase::InsufficientEvidence => case_files!("insufficient-evidence"),
        DemoCase::CheckerError => case_files!("checker-error"),
        DemoCase::Contamination => case_files!("contamination"),
        DemoCase::UnsupportedCoverage => case_files!("unsupported-coverage"),
        DemoCase::Cancellation => case_files!("cancellation"),
    };
    let data: CaseData = parse(selected[0].bytes())?;
    if data.intended_context_name != "AGENTS.md"
        || data.repeats > data.planned_repeats
        || data.planned_repeats > 12
        || (data.repeats == 0) != data.skipped_reason.is_some()
    {
        return Err(DemoError::InvalidFixture);
    }
    let grading_bytes = include_bytes!("../../tests/fixtures/demo/grading.toml");
    let grading = parse(grading_bytes)?;
    let observation_bytes = include_bytes!("../../tests/fixtures/demo/observations.toml");
    let observations = parse(observation_bytes)?;
    let task = include_str!("../../tests/fixtures/demo/task.txt");
    let response = include_str!("../../tests/fixtures/demo/response.txt");
    let mut files = selected.to_vec();
    files.extend([
        FixtureFile::new("grading.toml", grading_bytes),
        FixtureFile::new("observations.toml", observation_bytes),
        FixtureFile::new("task.txt", task.as_bytes()),
        FixtureFile::new("response.txt", response.as_bytes()),
    ]);
    let grading_digest = inventory_digest(&[FixtureFile::new("grading.toml", grading_bytes)]);
    Ok(DemoFixture {
        case,
        files,
        task,
        response,
        grading_digest,
        data,
        observations,
        grading,
    })
}

/// Canonical SHA-256: sorted paths, each path and byte string prefixed by its
/// unsigned 64-bit big-endian byte length. No filesystem metadata participates.
pub(crate) fn inventory_digest(files: &[FixtureFile]) -> String {
    let mut files: Vec<_> = files.iter().collect();
    files.sort_by_key(|file| file.path());
    let mut hash = Sha256::new();
    for file in files {
        hash.update((file.path.len() as u64).to_be_bytes());
        hash.update(file.path.as_bytes());
        hash.update((file.bytes.len() as u64).to_be_bytes());
        hash.update(file.bytes);
    }
    hex(&hash.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
