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
    async fn prepare_hosted_model(
        &self,
        _model: &crate::hosted_model::HostedModel,
    ) -> Result<(), BackendError> {
        Err(BackendError::Network(
            "hosted OpenCode requires the local Docker backend".into(),
        ))
    }

    async fn acquire_hosted_model(
        &self,
        _image: &ImageRef,
        _model: &crate::hosted_model::HostedModel,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        Err(BackendError::Network(
            "hosted OpenCode requires the local Docker backend".into(),
        ))
    }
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
    /// Finds a locally built image of `name`'s repository whose
    /// `contextaudit.recipe` label equals `recipe` and returns its exact
    /// identity: the image tagged `name` when its label matches, otherwise any
    /// other image of that repository with the label (see
    /// [`select_recipe_image`]). Never downloads anything.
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

/// A local image as a backend lists it: its ID, its `repo:tag` names, its
/// `contextaudit.recipe` label (if any) and its creation time (Unix seconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedImage {
    pub id: String,
    pub repo_tags: Vec<String>,
    pub label: Option<String>,
    pub created: i64,
}

/// `repo` of `repo:tag`; a `:` before the last `/` is a registry port.
pub fn image_repository(name: &str) -> &str {
    let name = name.split('@').next().unwrap_or_default();
    let slash = name.rfind('/');
    match name.rfind(':') {
        Some(colon) if slash.is_none_or(|s| colon > s) => &name[..colon],
        _ => name,
    }
}

/// The image a scenario pinned by recipe should use. `tagged` is the ID and
/// label of the image tagged `name`, if there is one. When its label matches
/// it wins; otherwise the newest image in `listed` that carries the label and
/// a tag in `name`'s repository is used, so one contextaudit version's `setup`
/// re-tagging `name` cannot hide another version's image. With neither, the
/// error is the one for the tagged image (mismatch) or a missing image.
pub fn select_recipe_image(
    name: &str,
    recipe: &str,
    tagged: Option<(&str, Option<&str>)>,
    listed: &[ListedImage],
) -> Result<ImageRef, BackendError> {
    if let Some((id, label)) = tagged
        && label == Some(recipe)
    {
        return verify_recipe_image(name, recipe, Some(id), label);
    }
    let repository = image_repository(name);
    let labeled = listed
        .iter()
        .filter(|image| image.label.as_deref() == Some(recipe))
        .filter(|image| {
            image
                .repo_tags
                .iter()
                .any(|tag| image_repository(tag) == repository)
        })
        .max_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
    match (labeled, tagged) {
        (Some(image), _) => verify_recipe_image(name, recipe, Some(&image.id), Some(recipe)),
        (None, Some((id, label))) => verify_recipe_image(name, recipe, Some(id), label),
        (None, None) => Err(BackendError::RecipeImageMissing(name.to_owned())),
    }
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

    fn listed(id: &str, tags: &[&str], label: Option<&str>, created: i64) -> ListedImage {
        ListedImage {
            id: id.to_owned(),
            repo_tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            label: label.map(str::to_owned),
            created,
        }
    }

    // Catches another version's setup moving the plain tag hiding this version's image.
    #[test]
    fn recipe_image_is_found_by_label_when_the_tag_points_elsewhere() {
        let recipe = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let tagged_id = format!("sha256:{}", "1".repeat(64));
        let old_id = format!("sha256:{}", "2".repeat(64));
        let new_id = format!("sha256:{}", "3".repeat(64));
        let tag = "contextaudit/node-candidate:1";
        let images = [
            listed(&tagged_id, &[tag], Some(&other), 30),
            listed(
                &old_id,
                &["contextaudit/node-candidate:r-aaaaaaaaaaaa"],
                Some(&recipe),
                10,
            ),
            listed(
                &new_id,
                &["contextaudit/node-candidate:r-aaaaaaaaaaaa"],
                Some(&recipe),
                20,
            ),
            listed(
                &format!("sha256:{}", "4".repeat(64)),
                &["example/elsewhere:1"],
                Some(&recipe),
                40,
            ),
        ];
        let tagged = Some((tagged_id.as_str(), Some(other.as_str())));
        let found = select_recipe_image(tag, &recipe, tagged, &images).unwrap();
        assert_eq!(found.name, tag);
        assert_eq!(found.digest, new_id);
        // Untagged entirely (plain tag gone), still found by label.
        let found = select_recipe_image(tag, &recipe, None, &images).unwrap();
        assert_eq!(found.digest, new_id);
        // A matching tag wins without the listing.
        let tagged = Some((tagged_id.as_str(), Some(recipe.as_str())));
        let found = select_recipe_image(tag, &recipe, tagged, &[]).unwrap();
        assert_eq!(found.digest, tagged_id);
    }

    // Catches the label lookup accepting a wrong image instead of the setup refusal.
    #[test]
    fn no_labeled_image_keeps_the_setup_refusal() {
        let recipe = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let id = format!("sha256:{}", "1".repeat(64));
        let tag = "contextaudit/node-candidate:1";
        let elsewhere = [
            listed(&id, &[tag], Some(&other), 1),
            listed(&id, &["example/elsewhere:1"], Some(&recipe), 2),
            listed(&id, &[], Some(&recipe), 3),
        ];
        let error =
            select_recipe_image(tag, &recipe, Some((&id, Some(&other))), &elsewhere).unwrap_err();
        assert!(
            matches!(error, BackendError::RecipeMismatch { .. }),
            "{error:?}"
        );
        assert!(error.to_string().contains("contextaudit setup"), "{error}");
        let error = select_recipe_image(tag, &recipe, None, &elsewhere).unwrap_err();
        assert!(
            matches!(error, BackendError::RecipeImageMissing(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("contextaudit setup"), "{error}");
    }

    #[test]
    fn image_repository_drops_only_the_tag() {
        assert_eq!(image_repository("a/b:1"), "a/b");
        assert_eq!(image_repository("host:5000/a/b:1"), "host:5000/a/b");
        assert_eq!(image_repository("host:5000/a/b"), "host:5000/a/b");
        assert_eq!(image_repository("a/b@sha256:abc"), "a/b");
    }

    #[tokio::test]
    async fn fake_backend_finds_recipe_images_by_label() {
        let recipe = format!("sha256:{}", "a".repeat(64));
        let other = format!("sha256:{}", "b".repeat(64));
        let own = format!("sha256:{}", "2".repeat(64));
        let tag = "contextaudit/node-candidate:1";
        let backend = fake::FakeBackend::new()
            .with_recipe_image(tag, &format!("sha256:{}", "1".repeat(64)), Some(&other))
            .with_recipe_image(
                "contextaudit/node-candidate:r-aaaaaaaaaaaa",
                &own,
                Some(&recipe),
            );
        let found = backend.resolve_recipe_image(tag, &recipe).await.unwrap();
        assert_eq!(found.digest, own);
        let refused = fake::FakeBackend::new()
            .with_recipe_image(tag, &own, Some(&other))
            .resolve_recipe_image(tag, &recipe)
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("contextaudit setup"),
            "{refused}"
        );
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
