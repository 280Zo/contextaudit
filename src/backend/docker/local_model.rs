//! Per-trial Ollama socket gate and network-disabled assistant container.

use std::collections::HashMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bollard::models::{ContainerCreateBody, HostConfig};

use super::network::{RelayDaemon, daemon};
use super::{DockerBackend, DockerSandbox, PATH_ENV, RUN_LABEL, USER, container_body, lock};
use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::backend::{ExecResult, Sandbox};
use crate::error::BackendError;
use crate::local_model::{FORWARD_SCRIPT, GATE_SCRIPT, LocalModel, parse_gate_summary};
use crate::network::{NetworkEvidence, RELAY_IMAGE};

const BOOT: &str = "import os;exec(compile(os.environ['CTXY_GATE_SOURCE'],'gate.py','exec'),{'__name__':'__main__','__file__':'gate.py'})";

fn error(message: impl ToString) -> BackendError {
    BackendError::Network(message.to_string())
}

/// No world-writable paths. The private parent also excludes host group peers.
pub(super) fn socket_dir() -> Result<Arc<tempfile::TempDir>, BackendError> {
    let root = tempfile::Builder::new()
        .prefix("contextaudit-gate-")
        .tempdir()
        .map_err(error)?;
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).map_err(error)?;
    let gate = root.path().join("socket");
    std::fs::create_dir(&gate).map_err(error)?;
    std::fs::set_permissions(&gate, std::fs::Permissions::from_mode(0o2770)).map_err(error)?;
    Ok(Arc::new(root))
}

fn gate_body(
    run_id: &str,
    model: &LocalModel,
    bind: &str,
    group: &str,
    port: u16,
) -> ContainerCreateBody {
    let memory = 128 * 1024 * 1024;
    ContainerCreateBody {
        image: Some(RELAY_IMAGE.into()),
        entrypoint: Some(vec![]),
        cmd: Some(vec![
            "/usr/local/bin/python3".into(),
            "-I".into(),
            "-c".into(),
            BOOT.into(),
            "--socket".into(),
            "/gate/ollama.sock".into(),
            "--model".into(),
            model.model.clone(),
            "--upstream".into(),
            format!("127.0.0.1:{port}"),
        ]),
        user: Some(USER.into()),
        env: Some(vec![
            PATH_ENV.into(),
            format!("CTXY_GATE_SOURCE={GATE_SCRIPT}"),
        ]),
        labels: Some(HashMap::from([(RUN_LABEL.into(), run_id.into())])),
        network_disabled: Some(false),
        host_config: Some(HostConfig {
            network_mode: Some("host".into()),
            binds: Some(vec![format!("{bind}:/gate:rw")]),
            group_add: Some(vec![group.into()]),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            readonly_rootfs: Some(true),
            memory: Some(memory),
            memory_swap: Some(memory),
            pids_limit: Some(64),
            tmpfs: Some(HashMap::from([(
                "/tmp".into(),
                "rw,noexec,nosuid,nodev,size=8m,uid=65534,gid=65534,mode=0700".into(),
            )])),
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(super) fn trial_body(
    image: &str,
    run_id: &str,
    bind: &str,
    group: &str,
) -> ContainerCreateBody {
    let mut body = container_body(image, run_id);
    let host = body.host_config.as_mut().expect("base host config");
    host.binds = Some(vec![format!("{bind}:/gate:ro")]);
    host.group_add = Some(vec![group.into()]);
    body
}

struct Built {
    root: Arc<tempfile::TempDir>,
    gate: String,
    trial: String,
}

async fn cleanup(
    daemon: &dyn RelayDaemon,
    ids: &[&str],
    root: &tempfile::TempDir,
) -> Result<(), BackendError> {
    let mut failed = false;
    for id in ids {
        failed |= daemon.remove_container(id).await.is_err();
    }
    failed |= remove_dir(root).is_err();
    if failed {
        Err(error(
            "removing a local-model trial's containers or socket folder failed",
        ))
    } else {
        Ok(())
    }
}

fn remove_dir(root: &tempfile::TempDir) -> Result<(), BackendError> {
    match std::fs::remove_dir_all(root.path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(error(e)),
    }
}

async fn build(
    daemon: &dyn RelayDaemon,
    run_id: &str,
    image: &str,
    model: &LocalModel,
    root: Arc<tempfile::TempDir>,
    port: u16,
) -> Result<Built, BackendError> {
    let bind = root.path().join("socket");
    let group = std::fs::metadata(&bind).map_err(error)?.gid().to_string();
    let bind = bind
        .to_str()
        .ok_or_else(|| error("non-UTF-8 socket folder"))?;
    let mut made = Vec::new();
    let result = async {
        let gate = daemon
            .create_container(gate_body(run_id, model, bind, &group, port))
            .await?;
        made.push(gate.clone());
        daemon.start_relay(&gate).await?;
        let start = Instant::now();
        loop {
            if daemon.relay_ready(&gate).await? {
                break;
            }
            if start.elapsed() >= Duration::from_secs(10) {
                return Err(error("the model gate did not become ready in time"));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let trial = daemon
            .create_container(trial_body(image, run_id, bind, &group))
            .await?;
        made.push(trial.clone());
        daemon.start_assistant(&trial).await?;
        Ok((gate, trial))
    }
    .await;
    match result {
        Ok((gate, trial)) => Ok(Built { root, gate, trial }),
        Err(failure) => {
            let ids: Vec<_> = made.iter().rev().map(String::as_str).collect();
            if cleanup(daemon, &ids, &root).await.is_err() {
                Err(error(format!(
                    "{failure}; cleaning up afterwards also failed"
                )))
            } else {
                Err(failure)
            }
        }
    }
}

pub(super) async fn acquire_local_model(
    backend: &DockerBackend,
    image: &ImageRef,
    model: &LocalModel,
) -> Result<Box<dyn Sandbox>, BackendError> {
    if backend.is_closed() {
        return Err(BackendError::ShutDown);
    }
    LocalModel::new(&model.model).map_err(error)?;
    let model = model.clone();
    let reference = image.pinned_reference()?;
    let docker = backend.client()?.clone();
    let daemon = daemon(backend)?;
    let run_id = backend.run_id.clone();
    let port = backend.ollama_port;
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut tasks = lock(&backend.shared.tasks);
        if backend.is_closed() {
            return Err(BackendError::ShutDown);
        }
        tasks.retain(|task| !task.is_finished());
        let shared = Arc::clone(&backend.shared);
        tasks.push(tokio::spawn(async move {
            let result = async {
                let root = socket_dir()?;
                lock(&shared.local_model_dirs).push(root.clone());
                let built = build(daemon.as_ref(), &run_id, &reference, &model, root, port).await?;
                let sandbox = GateSandbox {
                    inner: DockerSandbox {
                        docker,
                        id: built.trial.clone(),
                    },
                    daemon,
                    built,
                };
                if shared.closed.load(Ordering::SeqCst) {
                    Box::new(sandbox).destroy().await?;
                    Err(BackendError::ShutDown)
                } else {
                    Ok(Box::new(sandbox) as Box<dyn Sandbox>)
                }
            }
            .await;
            if let Err(Ok(sandbox)) = tx.send(result) {
                let _ = sandbox.destroy().await;
            }
        }));
    }
    rx.await
        .map_err(|_| error("model gate setup ended early"))?
}

/// Called after the labeled containers have been swept on shutdown.
pub(super) fn sweep(backend: &DockerBackend) -> Result<(), BackendError> {
    let mut dirs = lock(&backend.shared.local_model_dirs);
    let mut failure = None;
    dirs.retain(|root| match remove_dir(root) {
        Ok(()) => false,
        Err(e) => {
            failure = Some(e);
            true
        }
    });
    failure.map_or(Ok(()), Err)
}

struct GateSandbox {
    inner: DockerSandbox,
    daemon: Arc<dyn RelayDaemon>,
    built: Built,
}

#[async_trait]
impl Sandbox for GateSandbox {
    fn work_dir(&self) -> &str {
        self.inner.work_dir()
    }
    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        if files
            .iter()
            .any(|file| file.rel_path == ".ctxy/forward.mjs")
        {
            return Err(error("the model forwarder path is reserved"));
        }
        let mut staged = files.to_vec();
        staged.push(StagedFile {
            rel_path: ".ctxy/forward.mjs".into(),
            contents: FORWARD_SCRIPT.as_bytes().to_vec(),
        });
        self.inner.put_files(&staged).await
    }
    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        self.inner.exec(inv, timeout).await
    }
    async fn network_evidence(&mut self) -> Result<Option<NetworkEvidence>, BackendError> {
        let log = self.daemon.stop_relay(&self.built.gate).await?;
        parse_gate_summary(&log).map(Some).map_err(error)
    }
    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        cleanup(
            self.daemon.as_ref(),
            &[&self.built.trial, &self.built.gate],
            &self.built.root,
        )
        .await
    }
}

#[cfg(test)]
mod tests;
