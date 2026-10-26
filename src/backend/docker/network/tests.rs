use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use bollard::models::{ContainerCreateBody, NetworkCreateRequest};

use super::*;
use crate::backend::Backend;

const SUMMARY: &str =
    "CTXY-RELAY-SUMMARY {\"allowed\":{\"api.example.test\":2},\"refused\":{\"other.test\":1}}\n";

fn image() -> ImageRef {
    ImageRef {
        name: "ctxy/netty".into(),
        digest: format!("sha256:{}", "d".repeat(64)),
    }
}

fn policy() -> NetworkPolicy {
    NetworkPolicy::new(&["api.example.test"]).unwrap()
}

#[derive(Default)]
struct ScriptedRelay {
    calls: Mutex<Vec<String>>,
    networks: Mutex<Vec<NetworkCreateRequest>>,
    containers: Mutex<Vec<ContainerCreateBody>>,
    connects: Mutex<Vec<(String, String, String)>>,
    fail_at: Option<&'static str>,
    never_ready: bool,
    stdout: &'static str,
    destroyed: AtomicBool,
}

impl ScriptedRelay {
    fn call(&self, operation: &str) -> Result<(), BackendError> {
        lock(&self.calls).push(operation.to_owned());
        if self.fail_at == Some(operation) {
            return Err(BackendError::Network(format!(
                "scripted failure at {operation}"
            )));
        }
        Ok(())
    }
    fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }
    fn position(&self, operation: &str) -> usize {
        self.calls()
            .iter()
            .position(|c| c == operation)
            .unwrap_or_else(|| panic!("{operation} not called: {:?}", self.calls()))
    }
}

#[async_trait]
impl RelayDaemon for ScriptedRelay {
    async fn create_network(&self, body: NetworkCreateRequest) -> Result<String, BackendError> {
        let private = body.internal == Some(true);
        self.call(if private {
            "network:private"
        } else {
            "network:outside"
        })?;
        lock(&self.networks).push(body);
        Ok(if private {
            "net-private"
        } else {
            "net-outside"
        }
        .to_owned())
    }
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError> {
        let relay = body
            .image
            .as_deref()
            .is_some_and(|i| i.starts_with("python@"));
        self.call(if relay {
            "create:relay"
        } else {
            "create:assistant"
        })?;
        lock(&self.containers).push(body);
        Ok(if relay { "relay-id" } else { "assistant-id" }.to_owned())
    }
    async fn connect_network(
        &self,
        network: &str,
        container: &str,
        alias: &str,
    ) -> Result<(), BackendError> {
        self.call("connect")?;
        lock(&self.connects).push((network.into(), container.into(), alias.into()));
        Ok(())
    }
    async fn start_relay(&self, _: &str) -> Result<(), BackendError> {
        self.call("start:relay")
    }
    async fn start_assistant(&self, _: &str) -> Result<(), BackendError> {
        self.call("start:assistant")
    }
    async fn relay_ready(&self, _: &str) -> Result<bool, BackendError> {
        self.call("ready")?;
        Ok(!self.never_ready)
    }
    async fn stop_relay(&self, _: &str) -> Result<String, BackendError> {
        self.call("stop:relay")?;
        Ok(self.stdout.to_owned())
    }
    async fn remove_container(&self, id: &str) -> Result<(), BackendError> {
        self.call(&format!("remove:{id}"))
    }
    async fn remove_network(&self, id: &str) -> Result<(), BackendError> {
        self.call(&format!("remove:{id}"))
    }
    async fn sweep_networks(&self, _: &str) -> Result<(), BackendError> {
        self.destroyed.store(true, Ordering::SeqCst);
        self.call("sweep:relay-networks")
    }
}

fn backend(daemon: Arc<ScriptedRelay>) -> DockerBackend {
    let backend = DockerBackend::new("synthetic-relay-run", 0);
    *lock(&backend.shared.network_daemon) = Some(daemon.clone());
    *lock(&backend.shared.label_sweep) = Some(Box::new(move || daemon.call("sweep:containers")));
    backend
}

#[test]
fn private_network_is_internal_with_isolated_gateway_and_labeled() {
    let body = private_network_body("net-a", "run-1");
    assert_eq!(body.name, "net-a");
    assert_eq!(body.internal, Some(true));
    let options = body.options.unwrap();
    assert_eq!(
        options["com.docker.network.bridge.gateway_mode_ipv4"],
        "isolated"
    );
    assert_eq!(
        options["com.docker.network.bridge.gateway_mode_ipv6"],
        "isolated"
    );
    let labels = body.labels.unwrap();
    assert_eq!(labels[super::super::RUN_LABEL], "run-1");
    assert_eq!(labels[NETWORK_LABEL], "1");
}

#[test]
fn outside_network_is_an_ordinary_bridge_that_is_still_swept() {
    let body = outside_network_body("net-b", "run-1");
    assert_eq!(body.internal, Some(false));
    assert!(body.options.is_none());
    let labels = body.labels.unwrap();
    assert_eq!(labels[super::super::RUN_LABEL], "run-1");
    assert_eq!(labels[NETWORK_LABEL], "1");
}

#[test]
fn relay_container_is_unprivileged_read_only_and_runs_the_shipped_script() {
    let hosts = vec!["api.example.test".to_owned(), "two.example.test".to_owned()];
    let body = relay_body("net-outside", "run-1", &hosts);
    assert_eq!(body.image.as_deref(), Some(crate::network::RELAY_IMAGE));
    assert_eq!(body.user.as_deref(), Some("65534:65534"));
    assert_eq!(body.entrypoint, Some(vec![]));
    let cmd = body.cmd.unwrap();
    assert_eq!(&cmd[..3], ["/usr/local/bin/python3", "-I", "-c"]);
    assert_eq!(
        &cmd[4..],
        [
            "--listen",
            "0.0.0.0:3128",
            "--allow",
            "api.example.test",
            "--allow",
            "two.example.test",
        ]
    );
    let env = body.env.unwrap();
    assert!(env.contains(&format!(
        "CTXY_RELAY_SOURCE={}",
        crate::network::RELAY_SCRIPT
    )));
    assert_eq!(body.labels.unwrap()[super::super::RUN_LABEL], "run-1");
    assert_eq!(body.network_disabled, Some(false));
    let host = body.host_config.unwrap();
    assert_eq!(host.network_mode.as_deref(), Some("net-outside"));
    assert_eq!(host.readonly_rootfs, Some(true));
    assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
    assert_eq!(
        host.security_opt,
        Some(vec!["no-new-privileges".to_owned()])
    );
    assert_eq!(host.memory, Some(256 * 1024 * 1024));
    assert_eq!(host.memory_swap, host.memory);
    assert_eq!(host.pids_limit, Some(128));
    assert!(host.binds.is_none() && host.mounts.is_none());
    assert!(host.tmpfs.unwrap().contains_key("/tmp"));
}

#[test]
fn assistant_container_joins_only_the_private_network_and_uses_the_relay_as_proxy() {
    let reference = image().pinned_reference().unwrap();
    let body = assistant_body(&reference, "net-private", "run-1");
    assert_eq!(body.image.as_deref(), Some(reference.as_str()));
    assert_eq!(body.network_disabled, Some(false));
    let env = body.env.unwrap();
    assert!(
        env.contains(&"HTTPS_PROXY=http://relay:3128".to_owned()),
        "{env:?}"
    );
    assert!(
        env.contains(&"https_proxy=http://relay:3128".to_owned()),
        "{env:?}"
    );
    assert!(!env.iter().any(|e| e.starts_with("HTTP_PROXY=")), "{env:?}");
    let host = body.host_config.unwrap();
    assert_eq!(host.network_mode.as_deref(), Some("net-private"));
    assert_eq!(host.cap_drop, Some(vec!["ALL".to_owned()]));
    assert_eq!(
        host.security_opt,
        Some(vec!["no-new-privileges".to_owned()])
    );
    assert_eq!(body.user.as_deref(), Some("65534:65534"));
    let endpoints = body.networking_config.unwrap().endpoints_config.unwrap();
    assert_eq!(endpoints.keys().collect::<Vec<_>>(), ["net-private"]);
    assert_eq!(body.labels.unwrap()[super::super::RUN_LABEL], "run-1");
}

#[tokio::test]
async fn acquire_builds_networks_relay_and_assistant_in_order() {
    let daemon = Arc::new(ScriptedRelay::default());
    let backend = backend(daemon.clone());
    let sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    let order = [
        "network:private",
        "network:outside",
        "create:relay",
        "connect",
        "start:relay",
        "ready",
        "create:assistant",
        "start:assistant",
    ];
    let positions: Vec<usize> = order.iter().map(|op| daemon.position(op)).collect();
    assert!(
        positions.windows(2).all(|w| w[0] < w[1]),
        "{:?}",
        daemon.calls()
    );
    assert_eq!(
        *lock(&daemon.connects),
        [(
            "net-private".to_owned(),
            "relay-id".to_owned(),
            "relay".to_owned()
        )]
    );
    sandbox.destroy().await.unwrap();
}

#[tokio::test]
async fn a_failure_creating_the_assistant_removes_the_relay_and_networks() {
    let daemon = Arc::new(ScriptedRelay {
        fail_at: Some("create:assistant"),
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let error = backend
        .acquire_networked(&image(), &policy())
        .await
        .err()
        .expect("acquire fails");
    assert!(error.to_string().contains("create:assistant"), "{error}");
    let calls = daemon.calls();
    for removed in [
        "remove:relay-id",
        "remove:net-private",
        "remove:net-outside",
    ] {
        assert!(
            calls.contains(&removed.to_owned()),
            "{removed} in {calls:?}"
        );
    }
    assert!(!calls.contains(&"remove:assistant-id".to_owned()));
}

#[tokio::test]
async fn a_relay_that_never_becomes_ready_fails_and_cleans_up() {
    let daemon = Arc::new(ScriptedRelay {
        never_ready: true,
        ..Default::default()
    });
    let reference = image().pinned_reference().unwrap();
    let error = build(
        daemon.as_ref(),
        "run-1",
        &reference,
        &["api.example.test".to_owned()],
        Duration::from_millis(60),
    )
    .await
    .err()
    .expect("build fails");
    assert!(
        error.0.to_string().contains("did not become ready"),
        "{}",
        error.0
    );
    let calls = daemon.calls();
    assert!(!calls.contains(&"create:assistant".to_owned()));
    for removed in [
        "remove:relay-id",
        "remove:net-private",
        "remove:net-outside",
    ] {
        assert!(
            calls.contains(&removed.to_owned()),
            "{removed} in {calls:?}"
        );
    }
}

#[tokio::test]
async fn evidence_is_parsed_from_the_relay_output() {
    let daemon = Arc::new(ScriptedRelay {
        stdout: SUMMARY,
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let mut sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    let evidence = sandbox.network_evidence().await.unwrap().expect("evidence");
    assert_eq!(evidence.allowed["api.example.test"], 2);
    assert_eq!(evidence.refused["other.test"], 1);
    sandbox.destroy().await.unwrap();
}

#[tokio::test]
async fn unreadable_relay_output_is_an_error_not_empty_evidence() {
    let daemon = Arc::new(ScriptedRelay {
        stdout: "garbage\n",
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let mut sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    assert!(sandbox.network_evidence().await.is_err());
    sandbox.destroy().await.unwrap();
}

#[tokio::test]
async fn destroy_removes_everything_and_reports_a_failure() {
    let daemon = Arc::new(ScriptedRelay::default());
    let backend = backend(daemon.clone());
    let sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    sandbox.destroy().await.unwrap();
    let calls = daemon.calls();
    let removed: Vec<_> = calls.iter().filter(|c| c.starts_with("remove:")).collect();
    assert_eq!(removed.len(), 4, "{calls:?}");
    assert!(daemon.position("remove:assistant-id") < daemon.position("remove:net-private"));

    let daemon = Arc::new(ScriptedRelay {
        fail_at: Some("remove:relay-id"),
        ..Default::default()
    });
    let backend = self::backend(daemon.clone());
    let sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    let error = sandbox.destroy().await.unwrap_err();
    assert!(matches!(error, BackendError::Network(_)), "{error:?}");
    // One failed removal must not stop the others.
    assert!(daemon.calls().contains(&"remove:net-outside".to_owned()));
}

#[tokio::test]
async fn shutdown_sweeps_relay_networks_after_the_containers() {
    let daemon = Arc::new(ScriptedRelay::default());
    let backend = backend(daemon.clone());
    let sandbox = backend
        .acquire_networked(&image(), &policy())
        .await
        .unwrap();
    drop(sandbox);
    backend.shutdown().await.unwrap();
    let calls = daemon.calls();
    assert_eq!(
        &calls[calls.len() - 2..],
        ["sweep:containers", "sweep:relay-networks"]
    );
    assert!(matches!(
        backend.acquire_networked(&image(), &policy()).await,
        Err(BackendError::ShutDown)
    ));
}
