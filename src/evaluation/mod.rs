//! Independent test execution contracts. This module never executes code.

pub mod adapters;
pub mod protocol;
pub(crate) mod request;

use crate::assistant::StagedFile;
use crate::backend::ExecResult;
use crate::candidate::CandidateBundle;
use crate::check::CheckSpec;
use crate::pack::EvaluationSpec;

/// Recipe-pinned images found on this machine before a run, keyed by
/// [`crate::assistant::ImageSpec::identity`].
pub type ResolvedImages = std::collections::BTreeMap<String, crate::assistant::ImageRef>;

/// Candidate bytes and trusted check assets remain separate through staging.
#[derive(Clone)]
pub struct EvaluationRequest {
    pub scenario_id: String,
    pub grading_digest: String,
    pub candidate: CandidateBundle,
    pub evaluation: EvaluationSpec,
    pub checks: Vec<CheckSpec>,
    pub checker_files: Vec<StagedFile>,
    pub driver_files: Vec<StagedFile>,
}

#[derive(Debug, Clone)]
pub struct EvaluationExecution {
    pub checks: Vec<CheckExecution>,
    pub elapsed_ms: u64,
}

/// Identity and timing supplied by the host, never by a checker response.
#[derive(Debug, Clone)]
pub struct CheckExecution {
    pub name: String,
    pub version: String,
    pub image_digest: String,
    /// Why the environments could not run the check. Kept for diagnosis only:
    /// results never quote it, so daemon messages cannot reach public output.
    pub setup_error: Option<String>,
    pub exec: ExecResult,
}
