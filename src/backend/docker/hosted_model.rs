//! One authenticated text request per isolated Docker trial.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::{DockerBackend, DockerSandbox, local_model, lock, network};
use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::backend::{ExecResult, Sandbox};
use crate::error::BackendError;
use crate::hosted_model::{HostService, HostedModel, MAX_PROMPT};
use crate::network::NetworkEvidence;

fn error(message: &'static str) -> BackendError {
    BackendError::Network(message.into())
}

pub(super) async fn acquire(
    backend: &DockerBackend,
    image: &ImageRef,
    model: &HostedModel,
) -> Result<Box<dyn Sandbox>, BackendError> {
    let service = backend
        .hosted
        .lock()
        .await
        .clone()
        .ok_or_else(|| error("hosted OpenCode model was not prepared"))?;
    let docker = backend.client()?.clone();
    let daemon = network::daemon(backend)?;
    let reference = image.pinned_reference()?;
    let run_id = backend.run_id.clone();
    let model = model.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut tasks = lock(&backend.shared.tasks);
        if backend.is_closed() {
            return Err(BackendError::ShutDown);
        }
        tasks.retain(|task| !task.is_finished());
        let shared = backend.shared.clone();
        tasks.push(tokio::spawn(async move {
            let result = async {
                use std::os::unix::fs::MetadataExt;
                let root = local_model::socket_dir()?;
                let bind = root.path().join("socket");
                let path = bind.join("hosted.sock");
                let listener = UnixListener::bind(&path)
                    .map_err(|_| error("cannot start hosted trial socket"))?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660))
                    .map_err(|_| error("cannot set hosted trial socket permissions"))?;
                let group = std::fs::metadata(&bind)
                    .map_err(|_| error("cannot inspect hosted trial socket directory"))?
                    .gid()
                    .to_string();
                let bind = bind
                    .to_str()
                    .ok_or_else(|| error("invalid hosted trial socket path"))?;
                let id = daemon
                    .create_container(local_model::trial_body(&reference, &run_id, bind, &group))
                    .await?;
                if let Err(err) = daemon.start_assistant(&id).await {
                    daemon.remove_container(&id).await?;
                    return Err(err);
                }
                let sandbox = Box::new(HostedSandbox {
                    inner: DockerSandbox { docker, id },
                    service,
                    listener: Some(listener),
                    model,
                    _root: root,
                    dispatched: false,
                });
                if shared.closed.load(std::sync::atomic::Ordering::SeqCst) {
                    sandbox.destroy().await?;
                    return Err(BackendError::ShutDown);
                }
                Ok(sandbox as Box<dyn Sandbox>)
            }
            .await;
            if let Err(Ok(sandbox)) = tx.send(result) {
                let _ = sandbox.destroy().await;
            }
        }));
    }
    rx.await
        .map_err(|_| error("hosted trial setup ended early"))?
}

struct HostedSandbox {
    inner: DockerSandbox,
    service: Arc<HostService>,
    listener: Option<UnixListener>,
    model: HostedModel,
    _root: Arc<tempfile::TempDir>,
    dispatched: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    prompt: String,
}

async fn respond(
    listener: UnixListener,
    host: &HostService,
    model: &HostedModel,
    timeout: Duration,
    dispatched: &mut bool,
) -> Result<(), BackendError> {
    // JSON may escape each character to as many as six bytes.
    const MAX_LINE: usize = MAX_PROMPT * 6 + 128;
    let (mut socket, _) = listener
        .accept()
        .await
        .map_err(|_| error("hosted trial socket failed"))?;
    drop(listener);
    let mut line = Vec::new();
    let n = BufReader::new(&mut socket)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)
        .await
        .map_err(|_| error("cannot read hosted trial request"))?;
    if n > MAX_LINE || line.last() != Some(&b'\n') {
        return Err(error("invalid hosted trial request size or framing"));
    }
    let request: Request =
        serde_json::from_slice(&line).map_err(|_| error("invalid hosted trial request"))?;
    let answer = host
        .generate(model, &request.prompt, timeout, dispatched)
        .await?;
    socket
        .write_all(answer.as_bytes())
        .await
        .map_err(|_| error("cannot deliver hosted trial result"))
}

#[async_trait]
impl Sandbox for HostedSandbox {
    fn work_dir(&self) -> &str {
        self.inner.work_dir()
    }
    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        self.inner.put_files(files).await
    }
    async fn exec(
        &mut self,
        invocation: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        let listener = self
            .listener
            .take()
            .ok_or_else(|| error("hosted trial supports only one request"))?;
        let inference = respond(
            listener,
            &self.service,
            &self.model,
            timeout,
            &mut self.dispatched,
        );
        tokio::pin!(inference);
        let exec = self.inner.exec(invocation, timeout);
        tokio::pin!(exec);
        tokio::select! {
            biased;
            result = &mut inference => {
                result?;
                exec.await
            }
            result = &mut exec => {
                let executed = result?;
                if executed.exit_code == Some(0) {
                    return Err(error("hosted trial exited without a completed bridge request"));
                }
                Ok(executed)
            },
        }
    }
    async fn network_evidence(&mut self) -> Result<Option<NetworkEvidence>, BackendError> {
        let mut evidence = NetworkEvidence::default();
        if self.dispatched {
            evidence
                .allowed
                .insert("POST /api/experimental/generate/text".into(), 1);
        }
        Ok(Some(evidence))
    }
    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        let Self { inner, _root, .. } = *self;
        let result = Box::new(inner).destroy().await;
        drop(_root);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::Request;

    #[test]
    fn hosted_socket_request_cannot_select_a_model_path_or_tool() {
        assert!(serde_json::from_str::<Request>(r#"{"prompt":"hello"}"#).is_ok());
        for invalid in [
            r#"{"prompt":"hello","model":"other/model"}"#,
            r#"{"prompt":"hello","path":"/api/session"}"#,
            r#"{"prompt":"hello","tools":[]}"#,
            r#"{"prompt":"hello","prompt":"different"}"#,
            r#"{"prompt":["hello"]}"#,
        ] {
            assert!(
                serde_json::from_str::<Request>(invalid).is_err(),
                "{invalid}"
            );
        }
    }
}
