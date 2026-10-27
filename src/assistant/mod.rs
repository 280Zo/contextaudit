pub mod claude_code;
pub mod mock;
pub mod opencode;

use serde::{Deserialize, Serialize};

use crate::backend::ExecResult;
use crate::cli::AssistantSpec;
use crate::credentials::Credential;
use crate::error::AssistantError;
use crate::network::NetworkPolicy;
use crate::pack::{Pack, Scenario};

/// A container image pinned by digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ImageRefFields", deny_unknown_fields)]
pub struct ImageRef {
    pub name: String,
    pub digest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageRefFields {
    name: String,
    digest: String,
}

impl TryFrom<ImageRefFields> for ImageRef {
    type Error = &'static str;

    fn try_from(raw: ImageRefFields) -> Result<Self, Self::Error> {
        let image = Self {
            name: raw.name,
            digest: raw.digest,
        };
        if image.name.is_empty()
            || image.name.len() > 255
            || image.name.starts_with(['-', '/', ':'])
            || image.name.ends_with(['/', ':'])
            || !image
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
        {
            return Err("invalid image name");
        }
        // A conservative Docker repository/tag grammar. Registry ports are
        // permitted only in the first component; tags only in the last.
        let parts: Vec<_> = image.name.split('/').collect();
        for (index, part) in parts.iter().enumerate() {
            if part.is_empty()
                || !part.as_bytes()[0].is_ascii_alphanumeric()
                || !part.as_bytes()[part.len() - 1].is_ascii_alphanumeric()
                || part.contains("..")
            {
                return Err("invalid image repository component");
            }
            if let Some((base, suffix)) = part.split_once(':')
                && (base.is_empty()
                    || suffix.is_empty()
                    || suffix.contains(':')
                    || (index != parts.len() - 1
                        && !(index == 0 && suffix.bytes().all(|b| b.is_ascii_digit()))))
            {
                return Err("invalid image registry port or tag");
            }
        }
        image
            .pinned_reference()
            .map_err(|_| "invalid image digest")?;
        Ok(image)
    }
}

impl ImageRef {
    /// Exact Docker identity, retaining the shared digest validation.
    pub fn pinned_reference(&self) -> Result<String, crate::error::BackendError> {
        let invalid =
            || crate::error::BackendError::InvalidImage(format!("{}@{}", self.name, self.digest));
        let hex = self
            .digest
            .strip_prefix("sha256:")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(invalid)?;
        let name = self.name.split('@').next().unwrap_or_default();
        let slash = name.rfind('/');
        let repo = match name.rfind(':') {
            Some(colon) if slash.is_none_or(|s| colon > s) => &name[..colon],
            _ => name,
        };
        if repo.is_empty() || repo.ends_with('/') {
            return Err(invalid());
        }
        Ok(format!("{repo}@sha256:{hex}"))
    }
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

impl Usage {
    /// All input the model read: uncached plus cache reads and cache writes.
    /// Unknown when the uncached count is unknown; a missing cache count is 0.
    pub fn total_input_tokens(&self) -> Option<u64> {
        self.input_tokens.map(|input| {
            input
                .saturating_add(self.cache_read_tokens.unwrap_or(0))
                .saturating_add(self.cache_write_tokens.unwrap_or(0))
        })
    }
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
    /// The only network access this assistant gets, or `None` for none at all.
    fn network_policy(&self) -> Option<NetworkPolicy> {
        None
    }
    /// The installed host Ollama model reached through a narrow socket gate.
    fn local_model(&self) -> Option<crate::local_model::LocalModel> {
        None
    }
    /// Values that must never appear in logs, errors or results.
    fn secrets(&self) -> Vec<String> {
        Vec::new()
    }
    /// A locally built image tag to resolve to an exact image before the run.
    fn local_image_tag(&self) -> Option<String> {
        None
    }
    /// Receives the exact image resolved from [`Assistant::local_image_tag`].
    fn use_image(&mut self, _image: ImageRef) {}
}

/// Builds the assistant adapter named by `spec`.
pub fn build_assistant(spec: &AssistantSpec) -> Result<Box<dyn Assistant>, AssistantError> {
    build_assistant_with(spec, None)
}

/// [`build_assistant`] for an assistant that needs a credential. Assistants
/// with no use for one ignore it.
pub fn build_assistant_with(
    spec: &AssistantSpec,
    credential: Option<&Credential>,
) -> Result<Box<dyn Assistant>, AssistantError> {
    match spec.name.as_str() {
        mock::NAME => Ok(Box::new(mock::MockAssistant::new(spec.model.as_deref())?)),
        opencode::NAME => Ok(Box::new(opencode::OpenCodeAssistant::new(
            spec.model.as_deref(),
        )?)),
        claude_code::NAME => {
            let credential = credential.ok_or(AssistantError::NeedsCredential)?;
            Ok(Box::new(claude_code::ClaudeCodeAssistant::new(
                spec.model.as_deref(),
                credential.clone(),
            )))
        }
        other => Err(AssistantError::Unknown(other.to_owned())),
    }
}
