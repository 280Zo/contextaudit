use super::super::network::RelayDaemon;
use super::super::{DockerBackend, lock};
use crate::assistant::ImageRef;
use crate::backend::Backend;
use crate::error::BackendError;
use crate::local_model::LocalModel;
use async_trait::async_trait;
use bollard::models::{ContainerCreateBody, NetworkCreateRequest};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Scripted {
    bodies: Mutex<Vec<ContainerCreateBody>>,
    calls: Mutex<Vec<String>>,
    fail: Option<&'static str>,
}

impl Scripted {
    fn call(&self, op: &str) -> Result<(), BackendError> {
        lock(&self.calls).push(op.into());
        if self.fail == Some(op) {
            return Err(BackendError::Network(op.into()));
        }
        Ok(())
    }
}

#[async_trait]
impl RelayDaemon for Scripted {
    async fn create_network(&self, _: NetworkCreateRequest) -> Result<String, BackendError> {
        panic!("no networks")
    }
    async fn connect_network(&self, _: &str, _: &str, _: &str) -> Result<(), BackendError> {
        panic!("no networks")
    }
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError> {
        let gate = body.image.as_ref().unwrap().starts_with("python@");
        let name = if gate { "gate" } else { "trial" };
        self.call(&format!("create:{name}"))?;
        lock(&self.bodies).push(body);
        Ok(name.into())
    }
    async fn start_relay(&self, _: &str) -> Result<(), BackendError> {
        self.call("start:gate")
    }
    async fn start_assistant(&self, _: &str) -> Result<(), BackendError> {
        self.call("start:trial")
    }
    async fn relay_ready(&self, _: &str) -> Result<bool, BackendError> {
        self.call("ready")?;
        Ok(true)
    }
    async fn stop_relay(&self, _: &str) -> Result<String, BackendError> {
        self.call("stop:gate")?;
        Ok(
            "CTXY-GATE-SUMMARY {\"allowed\":{\"POST /v1/chat/completions\":1},\"refused\":{}}"
                .into(),
        )
    }
    async fn remove_container(&self, id: &str) -> Result<(), BackendError> {
        self.call(&format!("remove:{id}"))
    }
    async fn remove_network(&self, _: &str) -> Result<(), BackendError> {
        panic!("no networks")
    }
    async fn sweep_networks(&self, _: &str) -> Result<(), BackendError> {
        self.call("sweep:networks")
    }
}

fn backend(daemon: Arc<Scripted>) -> DockerBackend {
    let backend = DockerBackend::new("synthetic-local-model", 0);
    *lock(&backend.shared.network_daemon) = Some(daemon.clone());
    *lock(&backend.shared.label_sweep) = Some(Box::new(move || daemon.call("sweep:containers")));
    backend
}

fn image() -> ImageRef {
    ImageRef {
        name: "ctxy/local".into(),
        digest: format!("sha256:{}", "a".repeat(64)),
    }
}

fn model() -> LocalModel {
    LocalModel::new("llama3.1:8b").unwrap()
}

fn folder(body: &ContainerCreateBody) -> std::path::PathBuf {
    let bind = &body.host_config.as_ref().unwrap().binds.as_ref().unwrap()[0];
    std::path::PathBuf::from(bind.split(":/gate:").next().unwrap())
        .parent()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn gate_and_trial_settings_are_narrow_and_start_in_order() {
    let daemon = Arc::new(Scripted::default());
    let backend = backend(daemon.clone());
    let sandbox = backend
        .acquire_local_model(&image(), &model())
        .await
        .unwrap();
    let root = {
        let bodies = lock(&daemon.bodies);
        assert_eq!(bodies.len(), 2);
        let gate = &bodies[0];
        assert_eq!(gate.user.as_deref(), Some("65534:65534"));
        let host = gate.host_config.as_ref().unwrap();
        assert_eq!(host.network_mode.as_deref(), Some("host"));
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(host.cap_drop.as_ref().unwrap(), &["ALL"]);
        assert_eq!(host.security_opt.as_ref().unwrap(), &["no-new-privileges"]);
        assert_eq!(host.memory, Some(128 * 1024 * 1024));
        assert_eq!(host.memory_swap, host.memory);
        assert_eq!(host.pids_limit, Some(64));
        assert_eq!(host.binds.as_ref().unwrap().len(), 1);
        assert!(host.binds.as_ref().unwrap()[0].ends_with(":/gate:rw"));
        assert!(
            gate.env
                .as_ref()
                .unwrap()
                .iter()
                .any(|v| v.starts_with("CTXY_GATE_SOURCE="))
        );
        assert!(
            gate.cmd
                .as_ref()
                .unwrap()
                .windows(2)
                .any(|v| v == ["--model", "llama3.1:8b"])
        );
        let trial = &bodies[1];
        assert_eq!(trial.network_disabled, Some(true));
        let trial_host = trial.host_config.as_ref().unwrap();
        assert_eq!(trial_host.network_mode.as_deref(), Some("none"));
        assert_eq!(trial_host.binds.as_ref().unwrap().len(), 1);
        assert!(trial_host.binds.as_ref().unwrap()[0].ends_with(":/gate:ro"));
        assert_eq!(trial_host.group_add, host.group_add);
        assert!(
            !trial
                .env
                .as_ref()
                .unwrap()
                .iter()
                .any(|v| v.contains("PROXY"))
        );
        folder(gate)
    };
    assert_eq!(
        &lock(&daemon.calls)[..],
        [
            "create:gate",
            "start:gate",
            "ready",
            "create:trial",
            "start:trial"
        ]
    );
    assert!(root.exists());
    sandbox.destroy().await.unwrap();
    assert!(!root.exists());
}

#[tokio::test]
async fn trial_creation_failure_removes_the_gate_and_socket_folder() {
    let daemon = Arc::new(Scripted {
        fail: Some("create:trial"),
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    assert!(
        backend
            .acquire_local_model(&image(), &model())
            .await
            .is_err()
    );
    assert!(lock(&daemon.calls).contains(&"remove:gate".to_owned()));
    let root = folder(&lock(&daemon.bodies)[0]);
    assert!(!root.exists());
}

#[tokio::test]
async fn gate_evidence_is_collected_and_destroy_attempts_all_cleanup() {
    let daemon = Arc::new(Scripted {
        fail: Some("remove:trial"),
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let mut sandbox = backend
        .acquire_local_model(&image(), &model())
        .await
        .unwrap();
    assert_eq!(
        sandbox.network_evidence().await.unwrap().unwrap().allowed["POST /v1/chat/completions"],
        1
    );
    assert!(sandbox.destroy().await.is_err());
    assert!(lock(&daemon.calls).contains(&"remove:gate".to_owned()));
}

#[tokio::test]
async fn shutdown_removes_socket_folders_even_when_the_caller_drops_the_sandbox() {
    let daemon = Arc::new(Scripted::default());
    let backend = backend(daemon.clone());
    let sandbox = backend
        .acquire_local_model(&image(), &model())
        .await
        .unwrap();
    let root = folder(&lock(&daemon.bodies)[0]);
    drop(sandbox);
    assert!(root.exists());
    backend.shutdown().await.unwrap();
    assert!(!root.exists());
    assert!(lock(&daemon.calls).contains(&"sweep:containers".to_owned()));
}
