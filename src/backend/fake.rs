//! A scripted backend for runner tests. Exec results come back in the order
//! they were pushed, and every call is recorded.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;

use super::{Backend, ExecResult, Sandbox};
use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::error::BackendError;
use crate::evaluation::{EvaluationExecution, EvaluationRequest};
use crate::network::{NetworkEvidence, NetworkPolicy};

/// Full inert request snapshot, with structured metadata encoded as JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationCall {
    pub scenario_id: String,
    pub grading_digest: String,
    pub candidate_files: Vec<StagedFile>,
    pub checker_files: Vec<StagedFile>,
    pub driver_files: Vec<StagedFile>,
    pub checks_json: String,
    pub evaluation_json: String,
}

/// One recorded backend call. `sandbox` numbers sandboxes from 0 in acquire order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    Evaluate {
        request: Box<EvaluationCall>,
    },
    PrepareImage(ImageRef),
    Acquire {
        sandbox: usize,
        image: ImageRef,
    },
    AcquireNetworked {
        sandbox: usize,
        image: ImageRef,
        hosts: Vec<String>,
    },
    AcquireLocalModel {
        sandbox: usize,
        image: ImageRef,
        model: String,
    },
    LocalContext {
        model: String,
    },
    NetworkEvidence {
        sandbox: usize,
    },
    PutFiles {
        sandbox: usize,
        files: Vec<StagedFile>,
    },
    Exec {
        sandbox: usize,
        inv: Invocation,
        timeout: Duration,
    },
    Destroy {
        sandbox: usize,
    },
    Shutdown,
}

/// How a scripted evaluation can fail instead of returning results.
#[derive(Debug)]
enum FakeEvaluationFailure {
    Error(String),
    CleanupFailed(EvaluationExecution),
}

/// A scripted exec outcome: a result, or an error with this message.
pub type FakeStep = Result<ExecResult, String>;

#[derive(Debug, Default)]
struct State {
    script: VecDeque<FakeStep>,
    evaluations: VecDeque<Result<EvaluationExecution, FakeEvaluationFailure>>,
    network_evidence: VecDeque<NetworkEvidence>,
    local_images: HashMap<String, ImageRef>,
    /// Tag to (image ID, `contextaudit.recipe` label).
    recipe_images: HashMap<String, (String, Option<String>)>,
    calls: Vec<FakeCall>,
    sandboxes: usize,
}

#[derive(Debug, Clone)]
pub struct FakeBackend {
    state: Arc<Mutex<State>>,
    isolates: bool,
    network: bool,
    local_model: bool,
    local_context: Option<u64>,
    images_missing: bool,
    assistant_image_missing: bool,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    /// A fake that reports `isolates() == true`.
    pub fn new() -> Self {
        Self {
            state: Arc::default(),
            isolates: true,
            network: false,
            local_model: false,
            local_context: Some(32768),
            images_missing: false,
            assistant_image_missing: false,
        }
    }

    pub fn with_isolation(mut self, isolates: bool) -> Self {
        self.isolates = isolates;
        self
    }

    /// Makes `supports_network()` true so networked acquires are scripted.
    pub fn with_network(mut self, network: bool) -> Self {
        self.network = network;
        self
    }

    pub fn with_local_model(mut self, enabled: bool) -> Self {
        self.local_model = enabled;
        self
    }

    /// The window `local_model_context` reports (default 32768).
    pub fn with_local_context(mut self, window: Option<u64>) -> Self {
        self.local_context = window;
        self
    }

    pub fn push_network_evidence(&self, evidence: NetworkEvidence) {
        self.lock().network_evidence.push_back(evidence);
    }

    /// Makes `resolve_local_image(tag)` answer with `image`.
    pub fn with_local_image(self, tag: &str, image: ImageRef) -> Self {
        self.lock().local_images.insert(tag.to_owned(), image);
        self
    }

    /// Makes `resolve_recipe_image(tag, ..)` find an image with this ID and
    /// label, and lists it for label lookups of other tags in its repository.
    pub fn with_recipe_image(self, tag: &str, id: &str, label: Option<&str>) -> Self {
        self.lock()
            .recipe_images
            .insert(tag.to_owned(), (id.to_owned(), label.map(str::to_owned)));
        self
    }

    /// Makes `prepare_evaluation` report a missing image.
    pub fn with_missing_images(mut self) -> Self {
        self.images_missing = true;
        self
    }

    /// Makes `prepare_image` report the assistant's image missing, as Docker
    /// does instead of pulling it.
    pub fn with_missing_assistant_image(mut self) -> Self {
        self.assistant_image_missing = true;
        self
    }

    pub fn push_result(&self, result: ExecResult) {
        self.lock().script.push_back(Ok(result));
    }

    pub fn push_error(&self, message: &str) {
        self.lock().script.push_back(Err(message.to_owned()));
    }

    pub fn push_evaluation_result(&self, result: EvaluationExecution) {
        self.lock().evaluations.push_back(Ok(result));
    }

    pub fn push_evaluation_error(&self, message: &str) {
        self.lock()
            .evaluations
            .push_back(Err(FakeEvaluationFailure::Error(message.to_owned())));
    }

    /// The checks finished and returned results, but removing the environments failed.
    pub fn push_evaluation_cleanup_failure(&self, result: EvaluationExecution) {
        self.lock()
            .evaluations
            .push_back(Err(FakeEvaluationFailure::CleanupFailed(result)));
    }

    /// A successful result with this stdout, exit code 0 and 1 ms elapsed.
    pub fn ok_result(stdout: &str) -> ExecResult {
        ExecResult {
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            exit_code: Some(0),
            timed_out: false,
            truncated: false,
            elapsed: Duration::from_millis(1),
        }
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[async_trait]
impl Backend for FakeBackend {
    fn supports_evaluation(&self) -> bool {
        true
    }

    async fn prepare_evaluation(&self, _images: &[String]) -> Result<(), BackendError> {
        if self.images_missing {
            return Err(BackendError::Evaluation("an image is missing"));
        }
        Ok(())
    }

    async fn resolve_local_image(&self, tag: &str) -> Result<ImageRef, BackendError> {
        self.lock()
            .local_images
            .get(tag)
            .cloned()
            .ok_or_else(|| BackendError::Network(format!("no local image {tag:?}")))
    }

    async fn resolve_recipe_image(
        &self,
        name: &str,
        recipe: &str,
    ) -> Result<ImageRef, BackendError> {
        let images = self.lock().recipe_images.clone();
        let tagged = images
            .get(name)
            .map(|(id, label)| (id.as_str(), label.as_deref()));
        let listed: Vec<super::ListedImage> = images
            .iter()
            .map(|(tag, (id, label))| super::ListedImage {
                id: id.clone(),
                repo_tags: vec![tag.clone()],
                label: label.clone(),
                created: 0,
            })
            .collect();
        super::select_recipe_image(name, recipe, tagged, &listed)
    }

    async fn evaluate(
        &self,
        request: &EvaluationRequest,
    ) -> Result<EvaluationExecution, BackendError> {
        let prepared = crate::evaluation::request::prepare_request(request)?;
        let request = prepared.request;
        let recorded = EvaluationCall {
            checks_json: serde_json::to_string(&request.checks).expect("check specs serialize"),
            evaluation_json: serde_json::to_string(&request.evaluation)
                .expect("evaluation specs serialize"),
            scenario_id: request.scenario_id,
            grading_digest: request.grading_digest,
            candidate_files: request.candidate.files,
            checker_files: request.checker_files,
            driver_files: request.driver_files,
        };
        let mut state = self.lock();
        state.calls.push(FakeCall::Evaluate {
            request: Box::new(recorded),
        });
        match state.evaluations.pop_front() {
            Some(Ok(result)) => Ok(result),
            Some(Err(FakeEvaluationFailure::Error(message))) => Err(BackendError::Exec(message)),
            Some(Err(FakeEvaluationFailure::CleanupFailed(execution))) => {
                Err(BackendError::EvaluationCleanup {
                    execution: Box::new(execution),
                })
            }
            None => Err(BackendError::Evaluation(
                "fake backend has no scripted evaluation left",
            )),
        }
    }
    async fn check_available(&self) -> Result<(), BackendError> {
        Ok(())
    }

    async fn prepare_image(&self, image: &ImageRef) -> Result<(), BackendError> {
        self.lock()
            .calls
            .push(FakeCall::PrepareImage(image.clone()));
        if self.assistant_image_missing {
            return Err(BackendError::ImageMissing(image.pinned_reference()?));
        }
        Ok(())
    }

    async fn acquire(&self, image: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError> {
        let mut state = self.lock();
        let id = state.sandboxes;
        state.sandboxes += 1;
        state.calls.push(FakeCall::Acquire {
            sandbox: id,
            image: image.clone(),
        });
        Ok(Box::new(FakeSandbox {
            id,
            state: Arc::clone(&self.state),
        }))
    }

    fn supports_network(&self) -> bool {
        self.network
    }

    fn supports_local_model(&self) -> bool {
        self.local_model
    }

    async fn local_model_context(
        &self,
        model: &crate::local_model::LocalModel,
    ) -> Result<Option<u64>, BackendError> {
        self.lock().calls.push(FakeCall::LocalContext {
            model: model.model.clone(),
        });
        Ok(self.local_context)
    }

    async fn acquire_local_model(
        &self,
        image: &ImageRef,
        model: &crate::local_model::LocalModel,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        if !self.local_model {
            return Err(BackendError::NetworkUnsupported);
        }
        let mut state = self.lock();
        let id = state.sandboxes;
        state.sandboxes += 1;
        state.calls.push(FakeCall::AcquireLocalModel {
            sandbox: id,
            image: image.clone(),
            model: model.model.clone(),
        });
        Ok(Box::new(FakeSandbox {
            id,
            state: Arc::clone(&self.state),
        }))
    }

    async fn acquire_networked(
        &self,
        image: &ImageRef,
        policy: &NetworkPolicy,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        if !self.network {
            return Err(BackendError::NetworkUnsupported);
        }
        let mut state = self.lock();
        let id = state.sandboxes;
        state.sandboxes += 1;
        state.calls.push(FakeCall::AcquireNetworked {
            sandbox: id,
            image: image.clone(),
            hosts: policy.allowed_hosts.clone(),
        });
        Ok(Box::new(FakeSandbox {
            id,
            state: Arc::clone(&self.state),
        }))
    }

    async fn shutdown(&self) -> Result<(), BackendError> {
        self.lock().calls.push(FakeCall::Shutdown);
        Ok(())
    }

    fn isolates(&self) -> bool {
        self.isolates
    }
}

pub struct FakeSandbox {
    id: usize,
    state: Arc<Mutex<State>>,
}

#[async_trait]
impl Sandbox for FakeSandbox {
    fn work_dir(&self) -> &str {
        "/work"
    }

    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        lock(&self.state).calls.push(FakeCall::PutFiles {
            sandbox: self.id,
            files: files.to_vec(),
        });
        Ok(())
    }

    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        let mut state = lock(&self.state);
        state.calls.push(FakeCall::Exec {
            sandbox: self.id,
            inv: inv.clone(),
            timeout,
        });
        match state.script.pop_front() {
            Some(Ok(result)) => Ok(result),
            Some(Err(message)) => Err(BackendError::Exec(message)),
            None => Err(BackendError::Exec(
                "fake backend has no scripted result left".to_owned(),
            )),
        }
    }

    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        lock(&self.state)
            .calls
            .push(FakeCall::Destroy { sandbox: self.id });
        Ok(())
    }

    async fn network_evidence(&mut self) -> Result<Option<NetworkEvidence>, BackendError> {
        let mut state = lock(&self.state);
        state
            .calls
            .push(FakeCall::NetworkEvidence { sandbox: self.id });
        Ok(state.network_evidence.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> ImageRef {
        ImageRef {
            name: "busybox:1.37".into(),
            digest: "sha256:00".into(),
        }
    }

    fn inv() -> Invocation {
        Invocation {
            argv: vec!["true".into()],
            env: Vec::new(),
        }
    }

    #[tokio::test]
    async fn fake_replays_script_in_order_and_records_calls() {
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result("one"));
        fake.push_error("boom");
        let backend: Box<dyn Backend> = Box::new(fake.clone());
        let mut sandbox = backend.acquire(&image()).await.unwrap();
        let file = StagedFile {
            rel_path: "AGENTS.md".into(),
            contents: b"x".to_vec(),
        };
        sandbox
            .put_files(std::slice::from_ref(&file))
            .await
            .unwrap();
        let t = Duration::from_secs(1);
        assert_eq!(sandbox.exec(&inv(), t).await.unwrap().stdout, b"one");
        assert!(sandbox.exec(&inv(), t).await.is_err());
        assert!(sandbox.exec(&inv(), t).await.is_err());
        sandbox.destroy().await.unwrap();
        backend.shutdown().await.unwrap();
        let calls = fake.calls();
        assert_eq!(calls.len(), 7);
        assert_eq!(
            calls[1],
            FakeCall::PutFiles {
                sandbox: 0,
                files: vec![file]
            }
        );
        assert_eq!(calls[5], FakeCall::Destroy { sandbox: 0 });
        assert_eq!(calls[6], FakeCall::Shutdown);
        assert!(backend.isolates());
        assert!(!FakeBackend::new().with_isolation(false).isolates());
    }
}
