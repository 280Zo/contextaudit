pub mod docker;
#[cfg(any(test, feature = "test-util"))]
pub mod fake;
pub mod local;

use std::time::Duration;

use async_trait::async_trait;

use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::cli::BackendKind;
use crate::error::BackendError;
use crate::network::{NetworkEvidence, NetworkPolicy};

/// Most bytes kept from each of stdout and stderr; the rest is read and dropped.
pub const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// The captured result of running an assistant invocation.
#[derive(Debug, Clone)]
pub struct ExecResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub truncated: bool,
    pub elapsed: Duration,
}

/// Where trials run. One backend serves a whole run.
#[async_trait]
pub trait Backend: Send + Sync {
    async fn evaluate(
        &self,
        _request: &crate::evaluation::EvaluationRequest,
    ) -> Result<crate::evaluation::EvaluationExecution, BackendError> {
        Err(BackendError::EvaluationUnsupported)
    }
    fn supports_evaluation(&self) -> bool {
        false
    }
    /// Confirms, before a run starts, that every image the independent checks
    /// need is already present. Never downloads. With nothing to check it
    /// succeeds; a backend that cannot run checks refuses when images are named.
    async fn prepare_evaluation(&self, images: &[String]) -> Result<(), BackendError> {
        if images.is_empty() {
            Ok(())
        } else {
            Err(BackendError::EvaluationUnsupported)
        }
    }
    async fn check_available(&self) -> Result<(), BackendError>;
    async fn prepare_image(&self, image: &ImageRef) -> Result<(), BackendError>;
    async fn acquire(&self, image: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError>;
    /// Whether [`Backend::acquire_networked`] works on this backend.
    fn supports_network(&self) -> bool {
        false
    }
    fn supports_local_model(&self) -> bool {
        false
    }
    async fn acquire_local_model(
        &self,
        _image: &ImageRef,
        _model: &crate::local_model::LocalModel,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        Err(BackendError::NetworkUnsupported)
    }
    /// The context window the model server is using for `model` right now,
    /// or `None` when it cannot say.
    async fn local_model_context(
        &self,
        _model: &crate::local_model::LocalModel,
    ) -> Result<Option<u64>, BackendError> {
        Err(BackendError::NetworkUnsupported)
    }
    /// Like [`Backend::acquire`], but the sandbox may reach only the hosts in
    /// `policy`, through an allow-list relay that belongs to this sandbox.
    async fn acquire_networked(
        &self,
        _image: &ImageRef,
        _policy: &NetworkPolicy,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        Err(BackendError::NetworkUnsupported)
    }
    /// Finds a locally built image by tag and returns its exact identity.
    /// Never downloads anything.
    async fn resolve_local_image(&self, _tag: &str) -> Result<ImageRef, BackendError> {
        Err(BackendError::NetworkUnsupported)
    }
    /// Finds the locally built image tagged `name` and returns its exact
    /// identity, only when its `contextaudit.recipe` label equals `recipe`.
    /// Never downloads anything.
    async fn resolve_recipe_image(
        &self,
        _name: &str,
        _recipe: &str,
    ) -> Result<ImageRef, BackendError> {
        Err(BackendError::Unsupported)
    }
    /// Removes everything this run created, including idle pooled sandboxes.
    async fn shutdown(&self) -> Result<(), BackendError>;
    /// Whether sandboxes are isolated from the host (network, files, environment).
    fn isolates(&self) -> bool;
}

/// A single-use place to run one trial.
#[async_trait]
pub trait Sandbox: Send {
    fn work_dir(&self) -> &str;
    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError>;
    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError>;
    async fn destroy(self: Box<Self>) -> Result<(), BackendError>;
    /// What the sandbox's network relay allowed and refused. `None` when the
    /// sandbox had no relay. Call after `exec` and before `destroy`.
    async fn network_evidence(&mut self) -> Result<Option<NetworkEvidence>, BackendError> {
        Ok(None)
    }
}

/// Builds the backend for `kind`. `prewarm` is clamped to 0..=10 and only used by Docker.
pub fn build_backend(kind: BackendKind, run_id: &str, prewarm: usize) -> Box<dyn Backend> {
    match kind {
        BackendKind::Docker => Box::new(docker::DockerBackend::new(run_id, prewarm)),
        BackendKind::Local => Box::new(local::LocalBackend::new()),
    }
}

/// The exact identity of the local image tagged `name`, given the image ID and
/// `contextaudit.recipe` label its backend reported: accepted only when the
/// label equals `recipe`. Shared by every backend so the check is the same.
pub fn verify_recipe_image(
    name: &str,
    recipe: &str,
    id: Option<&str>,
    label: Option<&str>,
) -> Result<ImageRef, BackendError> {
    if label != Some(recipe) {
        return Err(BackendError::RecipeMismatch {
            image: name.to_owned(),
            expected: recipe.to_owned(),
            found: match label {
                Some(found) => format!(
                    "{:?}",
                    crate::trial::sanitize(found)
                        .chars()
                        .take(100)
                        .collect::<String>()
                ),
                None => "missing".to_owned(),
            },
        });
    }
    let image = ImageRef {
        name: name.to_owned(),
        digest: id.unwrap_or_default().to_owned(),
    };
    image.pinned_reference()?;
    Ok(image)
}

/// Rejects staged paths that are absolute, empty, or contain `.`, `..`, empty
/// components, backslashes or NUL. Upstream loaders check this too.
pub(crate) fn check_rel_path(rel: &str) -> Result<(), BackendError> {
    let ok = !rel.is_empty()
        && !rel.starts_with('/')
        && !rel.contains(['\\', '\0'])
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..");
    if ok {
        Ok(())
    } else {
        Err(BackendError::UnsafePath(rel.to_owned()))
    }
}

/// An output buffer that keeps at most [`MAX_OUTPUT_BYTES`] and remembers whether it dropped any.
#[derive(Debug, Default)]
pub(crate) struct CappedBuf {
    pub data: Vec<u8>,
    pub truncated: bool,
}

impl CappedBuf {
    pub fn push(&mut self, bytes: &[u8]) {
        self.push_limited(bytes, MAX_OUTPUT_BYTES);
    }

    pub(crate) fn push_limited(&mut self, bytes: &[u8], limit: usize) {
        let room = limit.saturating_sub(self.data.len());
        if bytes.len() > room {
            self.truncated = true;
        }
        self.data.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_path_rules() {
        for good in ["AGENTS.md", ".mock/prompt.txt", "a/b/c.md", ".github/x"] {
            assert!(check_rel_path(good).is_ok(), "{good:?}");
        }
        for bad in [
            "", "/a", "../a", "a/..", "a//b", "./a", "a/./b", "a\\b", "a\0b",
        ] {
            assert!(check_rel_path(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn recipe_image_needs_the_exact_label_and_a_valid_id() {
        let recipe = format!("sha256:{}", "a".repeat(64));
        let id = format!("sha256:{}", "1".repeat(64));
        let tag = "contextaudit/node-candidate:1";
        let image = verify_recipe_image(tag, &recipe, Some(&id), Some(&recipe)).unwrap();
        assert_eq!(
            image.pinned_reference().unwrap(),
            format!("contextaudit/node-candidate@{id}")
        );
        for label in [None, Some("sha256:other"), Some("")] {
            let error = verify_recipe_image(tag, &recipe, Some(&id), label).unwrap_err();
            assert!(
                matches!(error, BackendError::RecipeMismatch { .. }),
                "{error:?}"
            );
            assert!(error.to_string().contains("contextaudit setup"), "{error}");
        }
        for bad_id in [None, Some("sha256:abc")] {
            assert!(verify_recipe_image(tag, &recipe, bad_id, Some(&recipe)).is_err());
        }
    }

    #[test]
    fn capped_buf_drops_excess() {
        let mut buf = CappedBuf::default();
        buf.push(&vec![1; MAX_OUTPUT_BYTES - 1]);
        assert!(!buf.truncated);
        buf.push(&[2, 3]);
        assert!(buf.truncated);
        assert_eq!(buf.data.len(), MAX_OUTPUT_BYTES);
        assert_eq!(buf.data.last(), Some(&2));
        buf.push(&[4]);
        assert_eq!(buf.data.len(), MAX_OUTPUT_BYTES);
    }

    #[test]
    fn capped_buf_exact_fit_is_not_truncated() {
        let mut buf = CappedBuf::default();
        buf.push(&vec![0; MAX_OUTPUT_BYTES]);
        assert!(!buf.truncated);
        buf.push(&[]);
        assert!(!buf.truncated);
    }
}
