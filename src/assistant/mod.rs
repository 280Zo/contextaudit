pub mod mock;

use serde::{Deserialize, Serialize};

use crate::backend::ExecResult;
use crate::cli::AssistantSpec;
use crate::error::AssistantError;
use crate::pack::{Pack, Scenario};

/// A container image pinned by digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    pub name: String,
    pub digest: String,
}

/// A file placed in the trial work folder before the assistant runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedFile {
    pub rel_path: String,
    pub contents: Vec<u8>,
}

/// The process to start for one trial, as an argv list plus declared environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Token, cost and turn counts reported by an assistant. Unknown values are `None`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub cost_usd: Option<f64>,
    pub turns: Option<u32>,
}

/// What an assistant produced for one trial.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AssistantOutput {
    pub response: String,
    pub usage: Usage,
}

/// An adapter that knows how to stage, run and read one coding assistant.
pub trait Assistant: Send + Sync {
    fn name(&self) -> &str;
    fn model(&self) -> Option<&str>;
    fn image(&self) -> ImageRef;
    /// Context file paths the assistant reads natively, relative to the work folder.
    fn native_paths(&self) -> &[&'static str];
    fn requires_isolation(&self) -> bool;
    fn stage_files(&self, scenario: &Scenario) -> Vec<StagedFile>;
    fn invocation(&self, scenario: &Scenario) -> Invocation;
    fn parse_output(&self, exec: &ExecResult) -> AssistantOutput;
    /// Refuses a pack this assistant cannot run, before any trial.
    fn check_pack(&self, _pack: &Pack) -> Result<(), AssistantError> {
        Ok(())
    }
}

/// Builds the assistant adapter named by `spec`.
pub fn build_assistant(spec: &AssistantSpec) -> Result<Box<dyn Assistant>, AssistantError> {
    match spec.name.as_str() {
        mock::NAME => Ok(Box::new(mock::MockAssistant::new(spec.model.as_deref())?)),
        other => Err(AssistantError::Unknown(other.to_owned())),
    }
}
