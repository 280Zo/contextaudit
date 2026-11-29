//! Runs each trial in a fresh, network-less Docker container.

mod evaluation;
mod hosted_model;
mod local_model;
mod network;

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bollard::Docker;
use bollard::container::LogOutput;
use bollard::exec::{CreateExecOptions, StartExecOptions, StartExecResults};
use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{
    BuildImageOptionsBuilder, CreateImageOptionsBuilder, ListContainersOptionsBuilder,
    ListImagesOptionsBuilder, RemoveContainerOptionsBuilder, TagImageOptionsBuilder,
    UploadToContainerOptionsBuilder,
};
use futures_util::StreamExt;
use tokio::task::JoinHandle;

use super::{Backend, CappedBuf, ExecResult, Sandbox, check_rel_path};
use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::error::BackendError;

pub const RUN_LABEL: &str = "contextaudit.run";
pub const MAX_PREWARM: usize = 10;
const WORK_DIR: &str = "/work";
const USER: &str = "65534:65534";
const NOBODY: u64 = 65534;
const PATH_ENV: &str = "PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const PIDS_LIMIT: i64 = 256;
const MEMORY_BYTES: i64 = 1024 * 1024 * 1024;
const PING_TIMEOUT: Duration = Duration::from_secs(10);
const EXIT_POLLS: usize = 50;
const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(20);

fn docker_err(op: &'static str) -> impl FnOnce(bollard::errors::Error) -> BackendError {
    move |source| BackendError::Docker { op, source }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Debug, Default)]
struct Pool {
    ready: Vec<String>,
    pending: usize,
}

/// State shared with background creation tasks. Every container is created by a
/// task registered in `tasks`. `closed` is set while holding the `tasks` lock,
/// and tasks are only registered after checking `closed` under that lock, so
/// once `shutdown` has drained `tasks` no new container can be created.
/// Lock order: `tasks`, then `pools`.
#[derive(Default)]
struct Shared {
    pools: Mutex<HashMap<String, Pool>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    closed: AtomicBool,
    evaluation_used: AtomicBool,
    evaluation_cleanup_failed: AtomicBool,
    network_used: AtomicBool,
    local_model_dirs: Mutex<Vec<Arc<tempfile::TempDir>>>,
    #[cfg(test)]
    evaluation_daemon: Mutex<Option<Arc<dyn evaluation::EvaluationDaemon>>>,
    #[cfg(test)]
    network_daemon: Mutex<Option<Arc<dyn network::RelayDaemon>>>,
    #[cfg(test)]
    label_sweep: Mutex<Option<tests::LabelSweep>>,
}

/// What a creation task does with its result. Returns a container id that the
/// task must remove because nobody will use it.
type Deliver = Box<dyn FnOnce(&Shared, Result<String, BackendError>) -> Option<String> + Send>;

pub struct DockerBackend {
    docker: Result<Docker, String>,
    run_id: String,
    prewarm: usize,
    shared: Arc<Shared>,
    ollama_port: u16,
    hosted: tokio::sync::Mutex<Option<Arc<crate::hosted_model::HostService>>>,
}

impl DockerBackend {
    /// Connects with bollard's local defaults (honors `DOCKER_HOST`). A connect
    /// failure is reported by [`Backend::check_available`] and every other call.
    pub fn new(run_id: &str, prewarm: usize) -> Self {
        Self {
            docker: Docker::connect_with_local_defaults().map_err(|e| e.to_string()),
            run_id: run_id.to_owned(),
            prewarm: prewarm.min(MAX_PREWARM),
            shared: Arc::default(),
            ollama_port: 11434,
            hosted: Default::default(),
        }
    }

    /// Fake-server port for integration tests. Production always uses 11434.
    #[cfg(any(test, feature = "test-util"))]
    pub fn with_ollama_test_port(mut self, port: u16) -> Self {
        self.ollama_port = port;
        self
    }

    /// Builds `recipe` from its embedded files, tagged with its image name and
    /// its recipe tag ([`crate::recipe::build_tags`]) and labeled with its
    /// recipe hash. Any error in the build stream fails it.
    pub async fn build_recipe(&self, recipe: &crate::recipe::Recipe) -> Result<(), BackendError> {
        self.build_recipe_untagged(recipe).await?;
        self.tag_recipe_image(recipe, recipe.image).await
    }

    /// Gives the local image `image` (a tag or an image ID) `recipe`'s recipe
    /// tag. Docker moves the tag if another image had it.
    pub async fn tag_recipe_image(
        &self,
        recipe: &crate::recipe::Recipe,
        image: &str,
    ) -> Result<(), BackendError> {
        self.tag_local_image(image, &crate::recipe::recipe_tag(recipe))
            .await
    }

    /// Points `tag` (`repo:tag`) at the local image `image` (a tag or an image
    /// ID). Docker moves the tag if another image had it.
    pub async fn tag_local_image(&self, image: &str, tag: &str) -> Result<(), BackendError> {
        let docker = self.client()?;
        let repo = crate::backend::image_repository(tag);
        let version = tag
            .strip_prefix(repo)
            .and_then(|rest| rest.strip_prefix(':'))
            .unwrap_or("latest");
        let options = TagImageOptionsBuilder::default()
            .repo(repo)
            .tag(version)
            .build();
        docker
            .tag_image(image, Some(options))
            .await
            .map_err(|e| step_failure("tagging", tag, &e.to_string()))
    }

    /// The image ID `tag` points at, or `None` when no image has that tag.
    pub async fn local_image_id(&self, tag: &str) -> Result<Option<String>, BackendError> {
        let docker = self.client()?;
        match docker.inspect_image(tag).await {
            Ok(inspected) => Ok(inspected.id),
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => Ok(None),
            Err(e) => Err(step_failure("checking", tag, &e.to_string())),
        }
    }

    async fn build_recipe_untagged(
        &self,
        recipe: &crate::recipe::Recipe,
    ) -> Result<(), BackendError> {
        let docker = self.client()?;
        let fail = |reason: String| step_failure("building", recipe.image, &reason);
        let context = crate::recipe::build_context(recipe).map_err(|e| fail(e.to_string()))?;
        let labels = HashMap::from([(
            crate::recipe::RECIPE_LABEL,
            crate::recipe::recipe_hash(recipe),
        )]);
        let options = BuildImageOptionsBuilder::default()
            .t(recipe.image)
            .labels(&labels)
            .rm(true)
            .forcerm(true)
            .build();
        let mut build =
            Box::pin(docker.build_image(options, None, Some(bollard::body_full(context.into()))));
        while let Some(info) = build.next().await {
            let info = info.map_err(|e| fail(e.to_string()))?;
            if let Some(detail) = info.error_detail {
                return Err(fail(detail.message.unwrap_or_default()));
            }
        }
        Ok(())
    }

    /// Whether the image `reference`, pinned by digest, is on this machine.
    pub async fn has_pinned_image(&self, reference: &str) -> Result<bool, BackendError> {
        let docker = self.client()?;
        let pinned = pinned_from_reference(reference)?;
        match docker.inspect_image(&pinned).await {
            Ok(_) => Ok(true),
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => Ok(false),
            Err(e) => Err(step_failure("checking", &pinned, &e.to_string())),
        }
    }

    /// Pulls `reference`, which must be pinned by digest, and confirms it
    /// arrived. Any error in the pull stream fails it.
    pub async fn pull_pinned(&self, reference: &str) -> Result<(), BackendError> {
        let docker = self.client()?;
        let pinned = pinned_from_reference(reference)?;
        let options = CreateImageOptionsBuilder::default()
            .from_image(&pinned)
            .build();
        let mut pull = Box::pin(docker.create_image(Some(options), None, None));
        while let Some(progress) = pull.next().await {
            let progress =
                progress.map_err(|e| step_failure("pulling", &pinned, &e.to_string()))?;
            if let Some(detail) = progress.error_detail {
                let reason = detail.message.unwrap_or_default();
                return Err(step_failure("pulling", &pinned, &reason));
            }
        }
        docker
            .inspect_image(&pinned)
            .await
            .map_err(|e| step_failure("pulling", &pinned, &e.to_string()))?;
        Ok(())
    }

    fn client(&self) -> Result<&Docker, BackendError> {
        self.docker
            .as_ref()
            .map_err(|reason| BackendError::Unavailable(reason.clone()))
    }

    fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::SeqCst)
    }

    /// Refuses new sandboxes and returns the creation tasks still to await.
    fn close(&self) -> Vec<JoinHandle<()>> {
        let mut tasks = lock(&self.shared.tasks);
        self.shared.closed.store(true, Ordering::SeqCst);
        tasks.drain(..).collect()
    }

    /// Spawns a tracked task that creates one container and hands it to
    /// `deliver`. Must be called with the `tasks` lock held and `closed` false.
    fn spawn_create(
        &self,
        tasks: &mut Vec<JoinHandle<()>>,
        docker: &Docker,
        image: &str,
        deliver: Deliver,
    ) {
        tasks.retain(|h| !h.is_finished());
        let docker = docker.clone();
        let image = image.to_owned();
        let run_id = self.run_id.clone();
        let shared = Arc::clone(&self.shared);
        tasks.push(tokio::spawn(async move {
            let created = create_started(&docker, &image, &run_id).await;
            if let Some(id) = deliver(&shared, created) {
                let _ = remove(&docker, &id).await;
            }
        }));
    }

    /// Starts enough containers in the background to bring the pool for
    /// `image` back up to `prewarm`. Does nothing after shutdown.
    fn refill(&self, docker: &Docker, image: &str) {
        let mut tasks = lock(&self.shared.tasks);
        if self.is_closed() {
            return;
        }
        let need = {
            let mut pools = lock(&self.shared.pools);
            let pool = pools.entry(image.to_owned()).or_default();
            let need = self.prewarm.saturating_sub(pool.ready.len() + pool.pending);
            pool.pending += need;
            need
        };
        for _ in 0..need {
            let key = image.to_owned();
            let deliver: Deliver = Box::new(move |shared, created| {
                let mut pools = lock(&shared.pools);
                let pool = pools.entry(key).or_default();
                pool.pending = pool.pending.saturating_sub(1);
                match created {
                    Ok(id) if shared.closed.load(Ordering::SeqCst) => Some(id),
                    Ok(id) => {
                        pool.ready.push(id);
                        None
                    }
                    // The pool is an optimization; acquire creates on demand.
                    Err(_) => None,
                }
            });
            self.spawn_create(&mut tasks, docker, image, deliver);
        }
    }

    /// Creates a container for a caller. The creation runs in a tracked task so
    /// that a cancelled caller cannot leave an untracked container behind: if
    /// the caller is gone or shutdown has begun, the task removes it.
    async fn create_for_caller(
        &self,
        docker: &Docker,
        image: &str,
    ) -> Result<String, BackendError> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut tasks = lock(&self.shared.tasks);
            if self.is_closed() {
                return Err(BackendError::ShutDown);
            }
            let deliver: Deliver = Box::new(move |shared, created| match created {
                Ok(id) if shared.closed.load(Ordering::SeqCst) => {
                    let _ = tx.send(Err(BackendError::ShutDown));
                    Some(id)
                }
                Ok(id) => match tx.send(Ok(id)) {
                    Ok(()) => None,
                    Err(unsent) => unsent.ok(),
                },
                Err(e) => {
                    let _ = tx.send(Err(e));
                    None
                }
            });
            self.spawn_create(&mut tasks, docker, image, deliver);
        }
        rx.await
            .map_err(|_| BackendError::Exec("container creation task ended early".to_owned()))?
    }

    /// Lists every container with this run's label and force-removes it.
    async fn remove_labeled(&self, docker: &Docker) -> Result<(), BackendError> {
        #[cfg(test)]
        if let Some(sweep) = lock(&self.shared.label_sweep).as_ref() {
            return sweep();
        }
        let filters = HashMap::from([("label", vec![format!("{RUN_LABEL}={}", self.run_id)])]);
        let options = ListContainersOptionsBuilder::default()
            .all(true)
            .filters(&filters)
            .build();
        let containers = docker
            .list_containers(Some(options))
            .await
            .map_err(docker_err("list containers"))?;
        let mut first_err = None;
        for id in containers.into_iter().filter_map(|c| c.id) {
            if let Err(e) = remove(docker, &id).await {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }
}

#[async_trait]
impl Backend for DockerBackend {
    async fn evaluate(
        &self,
        request: &crate::evaluation::EvaluationRequest,
    ) -> Result<crate::evaluation::EvaluationExecution, BackendError> {
        evaluation::evaluate_pair(self, request).await
    }

    fn supports_evaluation(&self) -> bool {
        true
    }

    async fn prepare_evaluation(&self, images: &[String]) -> Result<(), BackendError> {
        evaluation::check_images(self, images).await
    }
    async fn check_available(&self) -> Result<(), BackendError> {
        let docker = self.client()?;
        match tokio::time::timeout(PING_TIMEOUT, docker.ping()).await {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => Err(BackendError::Unavailable(e.to_string())),
            Err(_) => Err(BackendError::Unavailable(format!(
                "no answer from the daemon within {} seconds",
                PING_TIMEOUT.as_secs()
            ))),
        }
    }

    fn supports_network(&self) -> bool {
        true
    }

    fn supports_local_model(&self) -> bool {
        true
    }

    async fn prepare_hosted_model(
        &self,
        model: &crate::hosted_model::HostedModel,
    ) -> Result<(), BackendError> {
        let mut slot = self.hosted.lock().await;
        if self.is_closed() {
            return Err(BackendError::ShutDown);
        }
        if slot.is_none() {
            *slot = Some(Arc::new(crate::hosted_model::HostService::open().await?));
        }
        slot.as_ref().expect("started above").ready(model).await?;
        if self.is_closed() {
            return Err(BackendError::ShutDown);
        }
        Ok(())
    }

    async fn acquire_hosted_model(
        &self,
        image: &ImageRef,
        model: &crate::hosted_model::HostedModel,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        hosted_model::acquire(self, image, model).await
    }

    async fn acquire_local_model(
        &self,
        image: &ImageRef,
        model: &crate::local_model::LocalModel,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        local_model::acquire_local_model(self, image, model).await
    }

    async fn local_model_context(
        &self,
        model: &crate::local_model::LocalModel,
    ) -> Result<Option<u64>, BackendError> {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.ollama_port));
        let model = model.clone();
        tokio::task::spawn_blocking(move || {
            crate::local_model::loaded_context_length(addr, &model, Duration::from_secs(5))
        })
        .await
        .map_err(|_| BackendError::Network("the context window check did not finish".into()))?
        .map_err(|error| BackendError::Network(error.to_string()))
    }

    async fn acquire_networked(
        &self,
        image: &ImageRef,
        policy: &crate::network::NetworkPolicy,
    ) -> Result<Box<dyn Sandbox>, BackendError> {
        network::acquire_networked(self, image, policy).await
    }

    async fn resolve_local_image(&self, tag: &str) -> Result<ImageRef, BackendError> {
        let docker = self.client()?;
        let inspected = docker
            .inspect_image(tag)
            .await
            .map_err(docker_err("inspect image"))?;
        image_ref_from_inspect(tag, inspected.id.as_deref())
    }

    async fn resolve_recipe_image(
        &self,
        name: &str,
        recipe: &str,
    ) -> Result<ImageRef, BackendError> {
        let docker = self.client()?;
        let inspected = match docker.inspect_image(name).await {
            Ok(inspected) => Some(inspected),
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => None,
            Err(error) => return Err(docker_err("inspect image")(error)),
        };
        let tagged = inspected.as_ref().map(|inspected| {
            let label = inspected
                .config
                .as_ref()
                .and_then(|config| config.labels.as_ref())
                .and_then(|labels| labels.get(crate::recipe::RECIPE_LABEL));
            (
                inspected.id.as_deref().unwrap_or_default(),
                label.map(String::as_str),
            )
        });
        if let Some((_, label)) = tagged
            && label == Some(recipe)
        {
            return super::select_recipe_image(name, recipe, tagged, &[]);
        }
        let filters = HashMap::from([(
            "label",
            vec![format!("{}={recipe}", crate::recipe::RECIPE_LABEL)],
        )]);
        let options = ListImagesOptionsBuilder::default()
            .filters(&filters)
            .build();
        let listed: Vec<super::ListedImage> = docker
            .list_images(Some(options))
            .await
            .map_err(docker_err("list images"))?
            .into_iter()
            .map(|image| super::ListedImage {
                label: image.labels.get(crate::recipe::RECIPE_LABEL).cloned(),
                id: image.id,
                repo_tags: image.repo_tags,
                created: image.created,
            })
            .collect();
        super::select_recipe_image(name, recipe, tagged, &listed)
    }

    async fn prepare_image(&self, image: &ImageRef) -> Result<(), BackendError> {
        let docker = self.client()?;
        let reference = image_ref(image)?;
        // Runs never download: `contextaudit setup` pulls every pinned image.
        match docker.inspect_image(&reference).await {
            Ok(_) => {}
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => return Err(BackendError::ImageMissing(reference)),
            Err(error) => return Err(docker_err("inspect image")(error)),
        }
        self.refill(docker, &reference);
        Ok(())
    }

    async fn acquire(&self, image: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError> {
        if self.is_closed() {
            return Err(BackendError::ShutDown);
        }
        let docker = self.client()?;
        let reference = image_ref(image)?;
        let pooled = lock(&self.shared.pools)
            .get_mut(&reference)
            .and_then(|pool| pool.ready.pop());
        let id = match pooled {
            Some(id) => id,
            None => self.create_for_caller(docker, &reference).await?,
        };
        if self.is_closed() {
            // Shutdown began meanwhile; its label sweep removes this container.
            return Err(BackendError::ShutDown);
        }
        self.refill(docker, &reference);
        Ok(Box::new(DockerSandbox {
            docker: docker.clone(),
            id,
        }))
    }

    /// Refuses further acquires, waits for every in-flight creation and its
    /// cleanup, then sweeps the label without competing with those tasks.
    async fn shutdown(&self) -> Result<(), BackendError> {
        let tasks = self.close();
        let docker = self.client()?;
        for handle in tasks {
            let _ = handle.await;
        }
        let hosted = self.hosted.lock().await.take();
        let hosted = match hosted {
            Some(hosted) => hosted.close().await,
            None => Ok(()),
        };
        lock(&self.shared.pools).clear();
        let containers = self.remove_labeled(docker).await;
        let networks = if self.shared.evaluation_used.load(Ordering::SeqCst) {
            evaluation::daemon(self)?.sweep_networks(&self.run_id).await
        } else {
            Ok(())
        };
        let relay_networks = if self.shared.network_used.load(Ordering::SeqCst) {
            network::sweep(self).await
        } else {
            Ok(())
        };
        let socket_dirs = local_model::sweep(self);
        containers?;
        networks?;
        relay_networks?;
        socket_dirs?;
        hosted?;
        if self.shared.evaluation_cleanup_failed.load(Ordering::SeqCst) {
            return Err(BackendError::Evaluation(
                "cleanup failed during an evaluation",
            ));
        }
        Ok(())
    }

    fn isolates(&self) -> bool {
        true
    }
}

pub struct DockerSandbox {
    docker: Docker,
    id: String,
}

#[async_trait]
impl Sandbox for DockerSandbox {
    fn work_dir(&self) -> &str {
        WORK_DIR
    }

    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        upload(&self.docker, &self.id, build_tar(files)?).await
    }

    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        if inv.argv.is_empty() {
            return Err(BackendError::EmptyArgv);
        }
        let start = Instant::now();
        let mut stdout = CappedBuf::default();
        let mut stderr = CappedBuf::default();
        let finished = tokio::time::timeout(
            timeout,
            run_exec(&self.docker, &self.id, inv, &mut stdout, &mut stderr),
        )
        .await;
        let (exit_code, timed_out) = match finished {
            Ok(result) => (result?, false),
            Err(_) => {
                // Docker cannot kill a single exec; the sandbox is single-use,
                // so stop the whole container.
                let _ = self.docker.kill_container(&self.id, None).await;
                (None, true)
            }
        };
        Ok(ExecResult {
            truncated: stdout.truncated || stderr.truncated,
            stdout: stdout.data,
            stderr: stderr.data,
            exit_code,
            timed_out,
            elapsed: start.elapsed(),
        })
    }

    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        remove(&self.docker, &self.id).await
    }
}

async fn run_exec(
    docker: &Docker,
    container: &str,
    inv: &Invocation,
    stdout: &mut CappedBuf,
    stderr: &mut CappedBuf,
) -> Result<Option<i64>, BackendError> {
    let mut env = vec![PATH_ENV.to_owned(), format!("WORK={WORK_DIR}")];
    env.extend(inv.env.iter().map(|(k, v)| format!("{k}={v}")));
    let options = CreateExecOptions {
        attach_stdin: Some(false),
        attach_stdout: Some(true),
        attach_stderr: Some(true),
        tty: Some(false),
        cmd: Some(inv.argv.clone()),
        env: Some(env),
        user: Some(USER.to_owned()),
        working_dir: Some(WORK_DIR.to_owned()),
        ..Default::default()
    };
    let exec = docker
        .create_exec(container, options)
        .await
        .map_err(docker_err("create exec"))?;
    let started = docker
        .start_exec(&exec.id, Some(StartExecOptions::default()))
        .await
        .map_err(docker_err("start exec"))?;
    let StartExecResults::Attached { mut output, input } = started else {
        return Err(BackendError::Exec("exec started detached".to_owned()));
    };
    while let Some(item) = output.next().await {
        match item.map_err(docker_err("read exec output"))? {
            LogOutput::StdOut { message } => stdout.push(&message),
            LogOutput::StdErr { message } => stderr.push(&message),
            LogOutput::StdIn { .. } | LogOutput::Console { .. } => {}
        }
    }
    drop(input);
    // The exit code can lag the end of the output stream by a moment.
    for _ in 0..EXIT_POLLS {
        let info = docker
            .inspect_exec(&exec.id)
            .await
            .map_err(docker_err("inspect exec"))?;
        if info.running != Some(true) {
            return Ok(info.exit_code);
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
    Ok(None)
}

/// Creates and starts one labeled trial container with the isolation settings.
async fn create_started(
    docker: &Docker,
    image: &str,
    run_id: &str,
) -> Result<String, BackendError> {
    let created = docker
        .create_container(None, container_body(image, run_id))
        .await
        .map_err(docker_err("create container"))?;
    if let Err(e) = prepare_started(docker, &created.id).await {
        let _ = remove(docker, &created.id).await;
        return Err(e);
    }
    Ok(created.id)
}

/// The create request for one trial container.
fn container_body(image: &str, run_id: &str) -> ContainerCreateBody {
    ContainerCreateBody {
        image: Some(image.to_owned()),
        cmd: Some(vec!["sleep".to_owned(), "86400".to_owned()]),
        user: Some(USER.to_owned()),
        env: Some(vec![PATH_ENV.to_owned()]),
        labels: Some(HashMap::from([(RUN_LABEL.to_owned(), run_id.to_owned())])),
        network_disabled: Some(true),
        host_config: Some(HostConfig {
            network_mode: Some("none".to_owned()),
            cap_drop: Some(vec!["ALL".to_owned()]),
            security_opt: Some(vec!["no-new-privileges".to_owned()]),
            pids_limit: Some(PIDS_LIMIT),
            memory: Some(MEMORY_BYTES),
            // Equal to `memory`, so swap adds nothing: 1 GiB is a hard cap.
            memory_swap: Some(MEMORY_BYTES),
            readonly_rootfs: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Starts the container and creates an empty `/work` owned by nobody, so an
/// exec works even before any file is uploaded.
async fn prepare_started(docker: &Docker, id: &str) -> Result<(), BackendError> {
    docker
        .start_container(id, None)
        .await
        .map_err(docker_err("start container"))?;
    upload(docker, id, build_tar(&[])?).await
}

async fn upload(docker: &Docker, id: &str, archive: Vec<u8>) -> Result<(), BackendError> {
    let options = UploadToContainerOptionsBuilder::default().path("/").build();
    docker
        .upload_to_container(id, Some(options), bollard::body_full(archive.into()))
        .await
        .map_err(docker_err("upload files"))
}

/// Force-removes a container and its anonymous volumes. A container that is
/// already gone counts as removed.
async fn remove(docker: &Docker, id: &str) -> Result<(), BackendError> {
    let options = RemoveContainerOptionsBuilder::default()
        .force(true)
        .v(true)
        .build();
    match docker.remove_container(id, Some(options)).await {
        Ok(()) => Ok(()),
        Err(bollard::errors::Error::DockerResponseServerError {
            status_code: 404, ..
        }) => Ok(()),
        Err(e) => Err(docker_err("remove container")(e)),
    }
}

/// `name@sha256:<hex>` for a reference written that way; anything else is refused.
pub(crate) fn pinned_from_reference(reference: &str) -> Result<String, BackendError> {
    let (name, digest) = reference
        .split_once('@')
        .ok_or_else(|| BackendError::InvalidImage(reference.to_owned()))?;
    ImageRef {
        name: name.to_owned(),
        digest: digest.to_owned(),
    }
    .pinned_reference()
}

/// A failed build or pull, naming the image; Docker's reason is cut to 500 characters.
fn step_failure(action: &'static str, image: &str, reason: &str) -> BackendError {
    let reason = crate::trial::sanitize(reason.trim());
    BackendError::ImageStep {
        action,
        image: image.to_owned(),
        reason: if reason.is_empty() {
            "Docker gave no reason".to_owned()
        } else {
            reason.chars().take(500).collect()
        },
    }
}

/// `name@sha256:<hex>`, dropping any tag from the name so the digest decides.
fn image_ref(image: &ImageRef) -> Result<String, BackendError> {
    image.pinned_reference()
}

/// The exact identity of a locally built image: the repository part of its
/// tag plus the image ID Docker reported for it.
fn image_ref_from_inspect(tag: &str, id: Option<&str>) -> Result<ImageRef, BackendError> {
    let id = id.unwrap_or_default();
    let candidate = ImageRef {
        name: tag.to_owned(),
        digest: id.to_owned(),
    };
    // Reuses the shared name and digest validation; the repository is whatever
    // precedes the `@` once any tag has been dropped.
    let pinned = candidate.pinned_reference()?;
    let repository = pinned.split('@').next().unwrap_or_default();
    Ok(ImageRef {
        name: repository.to_owned(),
        digest: id.to_owned(),
    })
}

/// A tar archive, extracted at `/`, holding `work/` and every staged file
/// under it, owned by nobody (65534). Folders are 0755, files 0644.
fn build_tar(files: &[StagedFile]) -> Result<Vec<u8>, BackendError> {
    build_tar_at("work", files)
}

fn build_tar_at(root: &str, files: &[StagedFile]) -> Result<Vec<u8>, BackendError> {
    if !matches!(root, "work" | "candidate" | "checker" | "input") {
        return Err(BackendError::Evaluation("invalid staging root"));
    }
    let mut dirs = BTreeSet::from([root.to_owned()]);
    for file in files {
        check_rel_path(&file.rel_path)?;
        let mut dir = root.to_owned();
        if let Some((parents, _)) = file.rel_path.rsplit_once('/') {
            for part in parents.split('/') {
                dir.push('/');
                dir.push_str(part);
                dirs.insert(dir.clone());
            }
        }
    }
    let tar_err = |path: &str| {
        let path = path.to_owned();
        move |source| BackendError::Io {
            op: "build upload archive for",
            path,
            source,
        }
    };
    let mut builder = tar::Builder::new(Vec::new());
    for dir in &dirs {
        let mut header = header(tar::EntryType::Directory, 0o755, 0);
        builder
            .append_data(&mut header, format!("{dir}/"), std::io::empty())
            .map_err(tar_err(dir))?;
    }
    for file in files {
        let mut header = header(tar::EntryType::Regular, 0o644, file.contents.len() as u64);
        builder
            .append_data(
                &mut header,
                format!("{root}/{}", file.rel_path),
                file.contents.as_slice(),
            )
            .map_err(tar_err(&file.rel_path))?;
    }
    builder.into_inner().map_err(tar_err(root))
}

fn header(kind: tar::EntryType, mode: u32, size: u64) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_mode(mode);
    header.set_uid(NOBODY);
    header.set_gid(NOBODY);
    header.set_size(size);
    header.set_mtime(0);
    header
}

#[cfg(test)]
mod tests {
    use super::*;

    // Replace only the external label sweep; shutdown and task joining stay real.
    pub(super) type LabelSweep = Box<dyn Fn() -> Result<(), BackendError> + Send + Sync>;

    const HEX: &str = "bdf57e528e45e4433820e045b29b4597825a1c9e38353532d90a01445013f82e";

    fn img(name: &str, digest: &str) -> ImageRef {
        ImageRef {
            name: name.into(),
            digest: digest.into(),
        }
    }

    #[test]
    fn step_failure_names_the_image_and_cleans_the_reason() {
        let error = step_failure(
            "building",
            "contextaudit/opencode:2.1.3",
            "npm ci failed\x1b[31m\n",
        );
        assert_eq!(
            error.to_string(),
            "building image \"contextaudit/opencode:2.1.3\" failed: npm ci failed?[31m"
        );
        let long = step_failure("pulling", "python@sha256:x", &"a".repeat(2000));
        assert!(long.to_string().ends_with(&"a".repeat(500)));
        assert!(!long.to_string().contains(&"a".repeat(501)));
        let empty = step_failure("pulling", "python@sha256:x", " \n");
        assert!(empty.to_string().ends_with("Docker gave no reason"));
    }

    #[test]
    fn container_body_isolates_and_caps_memory_with_no_swap() {
        let body = container_body("busybox@sha256:x", "run-1");
        assert_eq!(body.user.as_deref(), Some(USER));
        assert_eq!(body.network_disabled, Some(true));
        assert_eq!(body.labels.unwrap()[RUN_LABEL], "run-1");
        let host = body.host_config.unwrap();
        assert_eq!(host.network_mode.as_deref(), Some("none"));
        assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
        assert_eq!(
            host.security_opt,
            Some(vec!["no-new-privileges".to_owned()])
        );
        assert_eq!(host.pids_limit, Some(256));
        assert_eq!(host.memory, Some(1024 * 1024 * 1024));
        assert_eq!(host.memory_swap, host.memory);
        assert_eq!(host.binds, None);
        assert_eq!(host.mounts, None);
    }

    #[test]
    fn image_ref_pins_digest_and_drops_tag() {
        let digest = format!("sha256:{HEX}");
        for (name, repo) in [
            ("busybox:1.37", "busybox"),
            ("busybox", "busybox"),
            ("localhost:5000/team/tool:2", "localhost:5000/team/tool"),
            ("localhost:5000/tool", "localhost:5000/tool"),
            ("busybox:1.37@sha256:00", "busybox"),
        ] {
            assert_eq!(
                image_ref(&img(name, &digest)).unwrap(),
                format!("{repo}@{digest}")
            );
        }
    }

    #[test]
    fn a_local_image_is_identified_by_its_repository_and_image_id() {
        let id = format!("sha256:{HEX}");
        for (tag, repo) in [
            (
                "contextaudit/claude-code:2.1.308",
                "contextaudit/claude-code",
            ),
            ("tool", "tool"),
            ("localhost:5000/team/tool:2", "localhost:5000/team/tool"),
        ] {
            let image = image_ref_from_inspect(tag, Some(&id)).unwrap();
            assert_eq!(image, img(repo, &id), "{tag}");
            assert_eq!(image.pinned_reference().unwrap(), format!("{repo}@{id}"));
        }
        for bad in [None, Some(""), Some("sha256:abc"), Some("not-an-id")] {
            assert!(image_ref_from_inspect("tool:1", bad).is_err(), "{bad:?}");
        }
        assert!(image_ref_from_inspect(":1", Some(&id)).is_err());
    }

    #[test]
    fn image_ref_rejects_bad_digests() {
        for digest in ["", "sha256:abc", "md5:00", &format!("sha256:{HEX}0")] {
            assert!(image_ref(&img("busybox", digest)).is_err(), "{digest:?}");
        }
        assert!(image_ref(&img(":1", &format!("sha256:{HEX}"))).is_err());
    }

    #[test]
    fn tar_has_work_dir_parents_and_nobody_owner() {
        let files = [
            StagedFile {
                rel_path: "AGENTS.md".into(),
                contents: b"hi".to_vec(),
            },
            StagedFile {
                rel_path: ".mock/deep/prompt.txt".into(),
                contents: b"prompt".to_vec(),
            },
        ];
        let archive = build_tar(&files).unwrap();
        let mut reader = tar::Archive::new(archive.as_slice());
        let entries: Vec<(String, tar::EntryType, u32, u64, u64)> = reader
            .entries()
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                let h = e.header();
                (
                    e.path().unwrap().display().to_string(),
                    h.entry_type(),
                    h.mode().unwrap(),
                    h.uid().unwrap(),
                    h.gid().unwrap(),
                )
            })
            .collect();
        let dir = tar::EntryType::Directory;
        let reg = tar::EntryType::Regular;
        assert_eq!(
            entries,
            [
                ("work/".into(), dir, 0o755, NOBODY, NOBODY),
                ("work/.mock/".into(), dir, 0o755, NOBODY, NOBODY),
                ("work/.mock/deep/".into(), dir, 0o755, NOBODY, NOBODY),
                ("work/AGENTS.md".into(), reg, 0o644, NOBODY, NOBODY),
                (
                    "work/.mock/deep/prompt.txt".into(),
                    reg,
                    0o644,
                    NOBODY,
                    NOBODY
                ),
            ]
        );
    }

    #[test]
    fn tar_rejects_unsafe_paths() {
        for bad in ["/etc/passwd", "../x", "a/../../x", ""] {
            let files = [StagedFile {
                rel_path: bad.into(),
                contents: Vec::new(),
            }];
            assert!(
                matches!(build_tar(&files), Err(BackendError::UnsafePath(_))),
                "{bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn shutdown_waits_for_creation_cleanup_before_label_sweep() {
        let backend = DockerBackend::new("ordering", 0);
        let cleanup_finished = Arc::new(AtomicBool::new(false));
        let sweep_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (release, released) = tokio::sync::oneshot::channel();
        let finished = Arc::clone(&cleanup_finished);
        lock(&backend.shared.tasks).push(tokio::spawn(async move {
            // Model a tracked creation task paused before its removal completes.
            released.await.unwrap();
            finished.store(true, Ordering::SeqCst);
        }));
        lock(&backend.shared.pools).insert("busybox".into(), Pool::default());
        let shared = Arc::downgrade(&backend.shared);
        let sweeps = Arc::clone(&sweep_count);
        *lock(&backend.shared.label_sweep) = Some(Box::new(move || {
            assert!(
                cleanup_finished.load(Ordering::SeqCst),
                "label sweep ran before tracked creation cleanup completed"
            );
            assert!(lock(&shared.upgrade().unwrap().pools).is_empty());
            sweeps.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }));

        let mut shutdown = Box::pin(backend.shutdown());
        // Poll to the first suspension point, without sleeps or scheduler races.
        assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
        assert!(backend.is_closed());
        assert!(lock(&backend.shared.tasks).is_empty());
        assert_eq!(sweep_count.load(Ordering::SeqCst), 0);
        let image = img("busybox", &format!("sha256:{HEX}"));
        assert!(matches!(
            backend.acquire(&image).await,
            Err(BackendError::ShutDown)
        ));

        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), shutdown)
            .await
            .expect("shutdown did not finish after creation cleanup was released")
            .unwrap();
        assert_eq!(sweep_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn acquire_after_shutdown_is_refused() {
        let backend = DockerBackend::new("r", 2);
        backend.close();
        let image = img("busybox:1.37", &format!("sha256:{HEX}"));
        assert!(matches!(
            backend.acquire(&image).await,
            Err(BackendError::ShutDown)
        ));
    }

    #[tokio::test]
    async fn refill_after_shutdown_spawns_nothing() {
        let backend = DockerBackend::new("r", 2);
        backend.close();
        // Connecting is lazy, so this needs no daemon.
        let Ok(docker) = backend.docker.clone() else {
            return;
        };
        backend.refill(&docker, "busybox@sha256:00");
        assert!(lock(&backend.shared.tasks).is_empty());
        assert!(lock(&backend.shared.pools).is_empty());
    }

    #[test]
    fn prewarm_is_clamped() {
        assert_eq!(DockerBackend::new("r", 50).prewarm, MAX_PREWARM);
        assert_eq!(DockerBackend::new("r", 0).prewarm, 0);
    }
}
