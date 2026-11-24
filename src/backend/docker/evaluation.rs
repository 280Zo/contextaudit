//! Separate checker/candidate execution and owned cleanup.

use std::collections::HashMap;
use std::sync::Arc;
#[cfg(test)]
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bollard::models::{
    ContainerCreateBody, EndpointSettings, NetworkCreateRequest, NetworkingConfig,
};
use bollard::query_parameters::ListNetworksOptionsBuilder;
use tokio::io::AsyncWriteExt;

#[cfg(test)]
use super::PIDS_LIMIT;
use super::{
    BackendError, CappedBuf, CreateExecOptions, Docker, DockerBackend, EXIT_POLL_INTERVAL,
    EXIT_POLLS, ExecResult, LogOutput, PATH_ENV, RUN_LABEL, Shared, StagedFile, StartExecOptions,
    StartExecResults, StreamExt, USER, build_tar_at, container_body, docker_err, lock, remove,
};
use crate::check::CheckMethod;
#[cfg(test)]
use crate::check::CheckSpec;
use crate::evaluation::protocol::{CHECK_TIMEOUT, EVALUATION_TIMEOUT, MAX_STREAM_BYTES};
use crate::evaluation::request::{Prepared, prepare_request};
use crate::evaluation::{CheckExecution, EvaluationExecution, EvaluationRequest};

const EVALUATION_LABEL: &str = "contextaudit.evaluation";
const MISSING_IMAGE: &str = "a checker/candidate image is not on this machine and nothing is \
                             downloaded automatically; run `contextaudit setup`";

fn invalid(reason: &'static str) -> BackendError {
    BackendError::Evaluation(reason)
}

/// Which `tar` the container has. The Python images ship GNU tar; the Alpine
/// Node image ships BusyBox tar, which knows fewer options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TarFlavor {
    Gnu,
    Portable,
}

/// The fixed extraction command for `flavor`. Portable options are accepted by
/// both GNU and BusyBox tar; it only lacks `--no-overwrite-dir`, which keeps
/// tar from changing the modes of folders that already exist (the container's
/// own temporary mounts, writable only by the same unprivileged user).
pub(super) fn extract_argv(flavor: TarFlavor) -> Vec<String> {
    let common = ["tar", "-x", "-f", "-", "-C", "/"];
    let options: &[&str] = match flavor {
        TarFlavor::Gnu => &[
            "--no-same-owner",
            "--no-same-permissions",
            "--no-overwrite-dir",
        ],
        TarFlavor::Portable => &["-o", "--no-same-permissions"],
    };
    common
        .iter()
        .chain(options)
        .map(|s| (*s).to_owned())
        .collect()
}

#[async_trait]
pub(super) trait EvaluationDaemon: Send + Sync {
    async fn image_present(&self, image: &str) -> Result<(), BackendError>;
    async fn create_network(&self, body: NetworkCreateRequest) -> Result<String, BackendError>;
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError>;
    async fn start(&self, id: &str) -> Result<(), BackendError>;
    async fn upload(&self, id: &str, bytes: Vec<u8>, flavor: TarFlavor)
    -> Result<(), BackendError>;
    async fn service(&self, id: &str, argv: &[String]) -> Result<(), BackendError>;
    async fn check(
        &self,
        id: &str,
        argv: &[String],
        stdin: &[u8],
        timeout: Duration,
    ) -> Result<ExecResult, BackendError>;
    async fn remove_container(&self, id: &str) -> Result<(), BackendError>;
    async fn remove_network(&self, id: &str) -> Result<(), BackendError>;
    async fn sweep_networks(&self, run_id: &str) -> Result<(), BackendError>;
}

pub(super) fn daemon(backend: &DockerBackend) -> Result<Arc<dyn EvaluationDaemon>, BackendError> {
    #[cfg(test)]
    if let Some(daemon) = lock(&backend.shared.evaluation_daemon).as_ref() {
        return Ok(Arc::clone(daemon));
    }
    Ok(Arc::new(DockerDaemon(backend.client()?.clone())))
}

/// Inspects each image locally, in order, stopping at the first one missing.
/// There is deliberately no pull operation anywhere on the daemon seam.
pub(super) async fn check_images(
    backend: &DockerBackend,
    images: &[String],
) -> Result<(), BackendError> {
    if images.is_empty() {
        return Ok(());
    }
    let daemon = daemon(backend)?;
    for image in images {
        tokio::time::timeout(CHECK_TIMEOUT, daemon.image_present(image))
            .await
            .map_err(|_| invalid("image inspection timed out"))??;
    }
    Ok(())
}

pub(super) async fn evaluate_pair(
    backend: &DockerBackend,
    request: &EvaluationRequest,
) -> Result<EvaluationExecution, BackendError> {
    let start = Instant::now();
    if backend.is_closed() {
        return Err(BackendError::ShutDown);
    }
    let prepared = prepare_request(request)?;
    let daemon = daemon(backend)?;
    // Never call prepare_image: missing evaluator images must not be pulled.
    for image in [&prepared.candidate_image, &prepared.checker_image] {
        let remaining = EVALUATION_TIMEOUT
            .saturating_sub(start.elapsed())
            .min(CHECK_TIMEOUT);
        tokio::time::timeout(remaining, daemon.image_present(image))
            .await
            .map_err(|_| invalid("image inspection timed out"))??;
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut tasks = lock(&backend.shared.tasks);
        if backend.is_closed() {
            return Err(BackendError::ShutDown);
        }
        tasks.retain(|task| !task.is_finished());
        backend.shared.evaluation_used.store(true, Ordering::SeqCst);
        let shared = Arc::clone(&backend.shared);
        let run_id = backend.run_id.clone();
        tasks.push(tokio::spawn(async move {
            let result = run_owned(daemon.as_ref(), &run_id, &prepared, &shared, &tx, start).await;
            let _ = tx.send(result);
        }));
    }
    // Timing out drops only the receiver. The registered owner finishes any
    // in-flight create before cleanup; shutdown joins that owner before sweep.
    tokio::time::timeout(EVALUATION_TIMEOUT.saturating_sub(start.elapsed()), rx)
        .await
        .map_err(|_| invalid("evaluation deadline exceeded"))?
        .map_err(|_| invalid("evaluation owner ended unexpectedly"))?
}

async fn run_owned(
    daemon: &dyn EvaluationDaemon,
    run_id: &str,
    input: &Prepared,
    shared: &Shared,
    tx: &tokio::sync::oneshot::Sender<Result<EvaluationExecution, BackendError>>,
    start: Instant,
) -> Result<EvaluationExecution, BackendError> {
    let stopped = || {
        tx.is_closed()
            || shared.closed.load(Ordering::SeqCst)
            || start.elapsed() >= EVALUATION_TIMEOUT
    };
    let mut checks = Vec::new();
    for index in 0..input.request.checks.len() {
        if stopped() {
            return Err(invalid("evaluation cancelled or timed out"));
        }
        let attempt = run_pair(daemon, run_id, input, index, &stopped, start).await;
        let (exec, setup_error) = match attempt.result {
            Ok(exec) => (exec, None),
            Err(error) => {
                let message: String = crate::trial::sanitize(&error.to_string())
                    .chars()
                    .take(600)
                    .collect();
                let exec = ExecResult {
                    stdout: vec![],
                    stderr: vec![],
                    exit_code: None,
                    timed_out: start.elapsed() >= EVALUATION_TIMEOUT,
                    truncated: false,
                    elapsed: Duration::ZERO,
                };
                (exec, Some(message))
            }
        };
        checks.push(CheckExecution {
            name: input.request.checks[index].name.clone(),
            version: input.request.checks[index].version.clone(),
            image_digest: input.request.evaluation.checker_image.digest.clone(),
            setup_error,
            exec,
        });
        if attempt.cleanup_failed {
            shared
                .evaluation_cleanup_failed
                .store(true, Ordering::SeqCst);
            return Err(BackendError::EvaluationCleanup {
                execution: Box::new(EvaluationExecution {
                    checks,
                    elapsed_ms: millis(start.elapsed()),
                }),
            });
        }
    }
    Ok(EvaluationExecution {
        checks,
        elapsed_ms: millis(start.elapsed()),
    })
}

struct Attempt {
    result: Result<ExecResult, BackendError>,
    cleanup_failed: bool,
}

async fn run_pair(
    daemon: &dyn EvaluationDaemon,
    run_id: &str,
    input: &Prepared,
    index: usize,
    stopped: &(dyn Fn() -> bool + Sync),
    start: Instant,
) -> Attempt {
    let mut network = None;
    let mut containers = Vec::new();
    let spec = &input.request.checks[index];
    let result = async {
        let check_stop = || {
            if stopped() {
                Err(invalid("evaluation cancelled or timed out"))
            } else {
                Ok(())
            }
        };
        check_stop()?;
        let name = format!("contextaudit-eval-{:032x}", rand::random::<u128>());
        let net = daemon
            .create_network(network_body(&name, run_id, &spec.name))
            .await?;
        network = Some(net.clone());
        check_stop()?;
        let candidate = daemon
            .create_container(pair_container(
                &input.candidate_image,
                &name,
                run_id,
                &spec.name,
                true,
            ))
            .await?;
        containers.push(candidate.clone());
        check_stop()?;
        daemon.start(&candidate).await?;
        check_stop()?;
        let files: Vec<_> = input
            .request
            .candidate
            .files
            .iter()
            .chain(&input.request.driver_files)
            .cloned()
            .collect();
        let candidate_tar = match input.request.evaluation.runtime {
            crate::pack::Runtime::Python => TarFlavor::Gnu,
            crate::pack::Runtime::Node => TarFlavor::Portable,
        };
        daemon
            .upload(
                &candidate,
                build_tar_at("candidate", &files)?,
                candidate_tar,
            )
            .await?;
        check_stop()?;
        daemon
            .service(&candidate, &input.request.evaluation.candidate_argv)
            .await?;
        check_stop()?;
        let checker = daemon
            .create_container(pair_container(
                &input.checker_image,
                &name,
                run_id,
                &spec.name,
                false,
            ))
            .await?;
        containers.push(checker.clone());
        check_stop()?;
        daemon.start(&checker).await?;
        check_stop()?;
        daemon
            .upload(
                &checker,
                build_tar_at("checker", &input.request.checker_files)?,
                TarFlavor::Gnu,
            )
            .await?;
        check_stop()?;
        let argv = match &spec.method {
            CheckMethod::Command { argv } => argv.clone(),
            CheckMethod::PythonAst { .. } => {
                let target = input
                    .request
                    .candidate
                    .files
                    .iter()
                    .find(|f| f.rel_path == input.request.evaluation.target_file)
                    .expect("validated target");
                daemon
                    .upload(
                        &checker,
                        build_tar_at(
                            "input",
                            &[StagedFile {
                                rel_path: "solution.py".into(),
                                contents: target.contents.clone(),
                            }],
                        )?,
                        TarFlavor::Gnu,
                    )
                    .await?;
                vec![
                    "/usr/local/bin/python3".into(),
                    "-I".into(),
                    "/checker/ast_diagnostics.py".into(),
                ]
            }
            _ => return Err(invalid("unsupported check method")),
        };
        check_stop()?;
        let timeout = EVALUATION_TIMEOUT
            .saturating_sub(start.elapsed())
            .min(CHECK_TIMEOUT);
        let cancelled = async {
            while !stopped() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        // Cancelling an exec is safe here: both container IDs are owned and
        // removed below. Creation futures above are deliberately not dropped.
        tokio::select! {
            biased;
            () = cancelled => Err(invalid("evaluation cancelled or timed out")),
            result = daemon.check(&checker, &argv, &input.messages[index], timeout) => result,
        }
    }
    .await;
    let mut cleanup_failed = false;
    for id in containers.iter().rev() {
        cleanup_failed |= daemon.remove_container(id).await.is_err();
    }
    if let Some(id) = network {
        cleanup_failed |= daemon.remove_network(&id).await.is_err();
    }
    Attempt {
        result,
        cleanup_failed,
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn network_body(name: &str, run_id: &str, check: &str) -> NetworkCreateRequest {
    let mut resource_labels = labels(run_id, check);
    resource_labels.insert("contextaudit.evaluation-id".into(), name.into());
    NetworkCreateRequest {
        name: name.into(),
        driver: Some("bridge".into()),
        internal: Some(true),
        enable_ipv4: Some(true),
        enable_ipv6: Some(false),
        attachable: Some(false),
        options: Some(HashMap::from([
            (
                "com.docker.network.bridge.gateway_mode_ipv4".into(),
                "isolated".into(),
            ),
            (
                "com.docker.network.bridge.gateway_mode_ipv6".into(),
                "isolated".into(),
            ),
        ])),
        labels: Some(resource_labels),
        ..Default::default()
    }
}

fn labels(run_id: &str, check: &str) -> HashMap<String, String> {
    HashMap::from([
        (RUN_LABEL.into(), run_id.into()),
        (EVALUATION_LABEL.into(), "1".into()),
        ("contextaudit.check".into(), check.into()),
    ])
}

fn pair_container(
    image: &str,
    network: &str,
    run_id: &str,
    check: &str,
    candidate: bool,
) -> ContainerCreateBody {
    let mut body = container_body(image, run_id);
    body.labels = Some(labels(run_id, check));
    body.labels
        .as_mut()
        .expect("labels present")
        .insert("contextaudit.evaluation-id".into(), network.into());
    body.network_disabled = Some(false);
    body.entrypoint = Some(vec![]);
    body.cmd = Some(vec!["/bin/sleep".into(), "86400".into()]);
    body.working_dir = Some(if candidate { "/candidate" } else { "/checker" }.into());
    body.networking_config = Some(NetworkingConfig {
        endpoints_config: Some(HashMap::from([(
            network.into(),
            EndpointSettings {
                aliases: Some(vec![if candidate { "candidate" } else { "checker" }.into()]),
                ..Default::default()
            },
        )])),
    });
    let host = body.host_config.as_mut().expect("base host config");
    host.network_mode = Some(network.into());
    host.readonly_rootfs = Some(true);
    host.tmpfs = Some(
        ["/candidate", "/checker", "/input", "/artifacts", "/tmp"]
            .into_iter()
            .map(|path| {
                (
                    path.into(),
                    "rw,nosuid,nodev,size=32m,uid=65534,gid=65534,mode=0700".into(),
                )
            })
            .collect(),
    );
    body
}

struct DockerDaemon(Docker);

#[async_trait]
impl EvaluationDaemon for DockerDaemon {
    async fn image_present(&self, image: &str) -> Result<(), BackendError> {
        self.0
            .inspect_image(image)
            .await
            .map(|_| ())
            .map_err(|_| invalid(MISSING_IMAGE))
    }
    async fn create_network(&self, body: NetworkCreateRequest) -> Result<String, BackendError> {
        self.0
            .create_network(body)
            .await
            .map(|network| network.id)
            .map_err(docker_err("create evaluation network"))
    }
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError> {
        self.0
            .create_container(None, body)
            .await
            .map(|container| container.id)
            .map_err(docker_err("create evaluation container"))
    }
    async fn start(&self, id: &str) -> Result<(), BackendError> {
        self.0
            .start_container(id, None)
            .await
            .map_err(docker_err("start evaluation container"))
    }
    /// Docker refuses to copy into a read-only container, even into its small
    /// temporary areas. Stream our own validated archive (only directories and
    /// regular files, safe relative paths) into a fixed `tar` command that runs
    /// as the unprivileged user. No path or file content reaches a shell.
    async fn upload(
        &self,
        id: &str,
        bytes: Vec<u8>,
        flavor: TarFlavor,
    ) -> Result<(), BackendError> {
        let argv = extract_argv(flavor);
        let mut stdout = CappedBuf::default();
        let mut stderr = CappedBuf::default();
        let exit = tokio::time::timeout(
            CHECK_TIMEOUT,
            run_with_stdin(&self.0, id, &argv, "/", &bytes, &mut stdout, &mut stderr),
        )
        .await
        .map_err(|_| invalid("staging files timed out"))??;
        if exit != Some(0) {
            let detail: String = crate::trial::sanitize(&String::from_utf8_lossy(&stderr.data))
                .chars()
                .take(200)
                .collect();
            return Err(BackendError::Exec(format!(
                "staging files failed (exit {exit:?}): {detail}"
            )));
        }
        Ok(())
    }
    async fn service(&self, id: &str, argv: &[String]) -> Result<(), BackendError> {
        let exec = self
            .0
            .create_exec(id, exec_options(argv, "/candidate", false))
            .await
            .map_err(docker_err("create candidate service"))?;
        self.0
            .start_exec(
                &exec.id,
                Some(StartExecOptions {
                    detach: true,
                    ..Default::default()
                }),
            )
            .await
            .map_err(docker_err("start candidate service"))?;
        Ok(())
    }
    async fn check(
        &self,
        id: &str,
        argv: &[String],
        stdin: &[u8],
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        let start = Instant::now();
        let mut stdout = CappedBuf::default();
        let mut stderr = CappedBuf::default();
        let completed = tokio::time::timeout(
            timeout,
            run_with_stdin(
                &self.0,
                id,
                argv,
                "/checker",
                stdin,
                &mut stdout,
                &mut stderr,
            ),
        )
        .await;
        let (exit_code, timed_out) = match completed {
            Ok(result) => (result?, false),
            Err(_) => (None, true),
        };
        Ok(ExecResult {
            stdout: stdout.data,
            stderr: stderr.data,
            truncated: stdout.truncated || stderr.truncated,
            exit_code,
            timed_out,
            elapsed: start.elapsed(),
        })
    }
    async fn remove_container(&self, id: &str) -> Result<(), BackendError> {
        remove(&self.0, id).await
    }
    async fn remove_network(&self, id: &str) -> Result<(), BackendError> {
        match self.0.remove_network(id).await {
            Ok(()) => Ok(()),
            Err(bollard::errors::Error::DockerResponseServerError {
                status_code: 404, ..
            }) => Ok(()),
            Err(error) => Err(docker_err("remove evaluation network")(error)),
        }
    }
    async fn sweep_networks(&self, run_id: &str) -> Result<(), BackendError> {
        let filters = HashMap::from([(
            "label",
            vec![
                format!("{RUN_LABEL}={run_id}"),
                format!("{EVALUATION_LABEL}=1"),
            ],
        )]);
        let options = ListNetworksOptionsBuilder::default()
            .filters(&filters)
            .build();
        let networks = self
            .0
            .list_networks(Some(options))
            .await
            .map_err(docker_err("list evaluation networks"))?;
        let mut error = None;
        for id in networks.into_iter().filter_map(|network| network.id) {
            if let Err(failure) = self.remove_network(&id).await {
                error.get_or_insert(failure);
            }
        }
        error.map_or(Ok(()), Err)
    }
}

fn exec_options(argv: &[String], work: &str, stdin: bool) -> CreateExecOptions<String> {
    CreateExecOptions {
        cmd: Some(argv.to_vec()),
        attach_stdin: Some(stdin),
        attach_stdout: Some(stdin),
        attach_stderr: Some(stdin),
        tty: Some(false),
        env: Some(vec![PATH_ENV.into()]),
        user: Some(USER.into()),
        working_dir: Some(work.into()),
        ..Default::default()
    }
}

async fn run_with_stdin(
    docker: &Docker,
    id: &str,
    argv: &[String],
    work: &str,
    stdin: &[u8],
    stdout: &mut CappedBuf,
    stderr: &mut CappedBuf,
) -> Result<Option<i64>, BackendError> {
    let exec = docker
        .create_exec(id, exec_options(argv, work, true))
        .await
        .map_err(docker_err("create checker command"))?;
    let started = docker
        .start_exec(&exec.id, Some(StartExecOptions::default()))
        .await
        .map_err(docker_err("start checker command"))?;
    let StartExecResults::Attached {
        mut input,
        mut output,
    } = started
    else {
        return Err(invalid("checker did not attach"));
    };
    let write = async {
        input
            .write_all(stdin)
            .await
            .map_err(|_| invalid("checker input failed"))?;
        input
            .shutdown()
            .await
            .map_err(|_| invalid("checker input did not close"))
    };
    let read = async {
        while let Some(item) = output.next().await {
            match item.map_err(docker_err("read checker output"))? {
                LogOutput::StdOut { message } => stdout.push_limited(&message, MAX_STREAM_BYTES),
                LogOutput::StdErr { message } => stderr.push_limited(&message, MAX_STREAM_BYTES),
                _ => {}
            }
        }
        Ok::<(), BackendError>(())
    };
    tokio::try_join!(write, read)?;
    for _ in 0..EXIT_POLLS {
        let info = docker
            .inspect_exec(&exec.id)
            .await
            .map_err(docker_err("inspect checker command"))?;
        if info.running != Some(true) {
            return Ok(info.exit_code);
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
