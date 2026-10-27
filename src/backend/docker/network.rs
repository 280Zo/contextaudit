//! Per-trial private network and allow-list relay for assistants that need
//! limited network access. Every trial gets its own pair of networks and its
//! own relay, all removed when the trial's sandbox is destroyed.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bollard::Docker;
use bollard::models::{
    ContainerCreateBody, EndpointSettings, HostConfig, NetworkConnectRequest, NetworkCreateRequest,
    NetworkingConfig,
};
use bollard::query_parameters::{
    KillContainerOptionsBuilder, ListNetworksOptionsBuilder, LogsOptionsBuilder,
};
use futures_util::StreamExt;

use super::{
    BackendError, DockerBackend, DockerSandbox, ExecResult, LogOutput, PATH_ENV, RUN_LABEL,
    Sandbox, StagedFile, USER, container_body, docker_err, lock, prepare_started, remove,
};
use crate::assistant::{ImageRef, Invocation};
use crate::network::{NetworkEvidence, NetworkPolicy, RELAY_IMAGE, RELAY_SCRIPT, parse_summary};

pub(super) const NETWORK_LABEL: &str = "context-yield.relay-network";
const RELAY_ALIAS: &str = "relay";
const RELAY_PORT: u16 = 3128;
const RELAY_MEMORY_BYTES: i64 = 256 * 1024 * 1024;
const RELAY_PIDS_LIMIT: i64 = 128;
const READY_TIMEOUT: Duration = Duration::from_secs(10);
const READY_POLL: Duration = Duration::from_millis(100);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LOG_BYTES: usize = 64 * 1024;
/// Runs the relay script that is passed in an environment variable, so the
/// relay's filesystem can stay read-only and the relay is the container's
/// main process (Docker's stop signal reaches it).
const BOOT: &str = "import os;exec(compile(os.environ['CTXY_RELAY_SOURCE'],'relay.py','exec'),{'__name__':'__main__','__file__':'relay.py'})";

/// What this module needs from Docker. A fake stands in for it in tests.
#[async_trait]
pub(super) trait RelayDaemon: Send + Sync {
    async fn create_network(&self, body: NetworkCreateRequest) -> Result<String, BackendError>;
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError>;
    /// Attaches a container to a second network under an alias.
    async fn connect_network(
        &self,
        network: &str,
        container: &str,
        alias: &str,
    ) -> Result<(), BackendError>;
    async fn start_relay(&self, id: &str) -> Result<(), BackendError>;
    /// Starts the assistant container and creates its empty work folder.
    async fn start_assistant(&self, id: &str) -> Result<(), BackendError>;
    /// Whether the relay has announced that it is listening.
    async fn relay_ready(&self, id: &str) -> Result<bool, BackendError>;
    /// Sends the relay SIGTERM, waits for it to exit, returns its stdout.
    async fn stop_relay(&self, id: &str) -> Result<String, BackendError>;
    async fn remove_container(&self, id: &str) -> Result<(), BackendError>;
    async fn remove_network(&self, id: &str) -> Result<(), BackendError>;
    async fn sweep_networks(&self, run_id: &str) -> Result<(), BackendError>;
}

pub(super) fn daemon(backend: &DockerBackend) -> Result<Arc<dyn RelayDaemon>, BackendError> {
    #[cfg(test)]
    if let Some(daemon) = lock(&backend.shared.network_daemon).as_ref() {
        return Ok(Arc::clone(daemon));
    }
    Ok(Arc::new(RelayDocker(backend.client()?.clone())))
}

/// Builds a fresh private network, outside network, relay and assistant
/// container for one trial. The work runs in a task that shutdown waits for,
/// so a cancelled caller cannot leave resources behind.
pub(super) async fn acquire_networked(
    backend: &DockerBackend,
    image: &ImageRef,
    policy: &NetworkPolicy,
) -> Result<Box<dyn Sandbox>, BackendError> {
    if backend.is_closed() {
        return Err(BackendError::ShutDown);
    }
    let reference = image.pinned_reference()?;
    let daemon = daemon(backend)?;
    let docker = backend.client()?.clone();
    let hosts = policy.allowed_hosts.clone();
    let run_id = backend.run_id.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut tasks = lock(&backend.shared.tasks);
        if backend.is_closed() {
            return Err(BackendError::ShutDown);
        }
        tasks.retain(|task| !task.is_finished());
        backend.shared.network_used.store(true, Ordering::SeqCst);
        let shared = Arc::clone(&backend.shared);
        tasks.push(tokio::spawn(async move {
            let result =
                match build(daemon.as_ref(), &run_id, &reference, &hosts, READY_TIMEOUT).await {
                    Ok(built) => {
                        let sandbox = NetworkedSandbox {
                            inner: DockerSandbox {
                                docker,
                                id: built.assistant.clone(),
                            },
                            daemon: Arc::clone(&daemon),
                            built,
                        };
                        if shared.closed.load(Ordering::SeqCst) {
                            let _ = Box::new(sandbox).destroy().await;
                            Err(BackendError::ShutDown)
                        } else {
                            Ok(Box::new(sandbox) as Box<dyn Sandbox>)
                        }
                    }
                    Err((error, true)) => Err(BackendError::Network(format!(
                        "{error}; cleaning up afterwards also failed"
                    ))),
                    Err((error, false)) => Err(error),
                };
            if let Err(unsent) = tx.send(result)
                && let Ok(sandbox) = unsent
            {
                // Nobody is waiting any more (the caller was cancelled).
                let _ = sandbox.destroy().await;
            }
        }));
    }
    rx.await
        .map_err(|_| BackendError::Network("network setup ended early".to_owned()))?
}

/// Removes every relay network this run left behind.
pub(super) async fn sweep(backend: &DockerBackend) -> Result<(), BackendError> {
    daemon(backend)?.sweep_networks(&backend.run_id).await
}

/// Everything one networked sandbox owns.
struct Built {
    relay: String,
    assistant: String,
    private: String,
    outside: String,
}

/// The error, and whether cleaning up after it failed too.
type BuildFailure = (BackendError, bool);

/// Resources created so far, so a failure can remove exactly those.
#[derive(Default)]
struct Made {
    containers: Vec<String>,
    networks: Vec<String>,
}

impl Made {
    /// Containers first (newest first), then networks. True if anything failed.
    async fn remove_all(&self, daemon: &dyn RelayDaemon) -> bool {
        let mut failed = false;
        for id in self.containers.iter().rev() {
            failed |= daemon.remove_container(id).await.is_err();
        }
        for id in self.networks.iter().rev() {
            failed |= daemon.remove_network(id).await.is_err();
        }
        failed
    }
}

async fn build(
    daemon: &dyn RelayDaemon,
    run_id: &str,
    image: &str,
    hosts: &[String],
    ready_timeout: Duration,
) -> Result<Built, BuildFailure> {
    let mut made = Made::default();
    match build_steps(daemon, run_id, image, hosts, ready_timeout, &mut made).await {
        Ok(built) => Ok(built),
        Err(error) => {
            let cleanup_failed = made.remove_all(daemon).await;
            Err((error, cleanup_failed))
        }
    }
}

async fn build_steps(
    daemon: &dyn RelayDaemon,
    run_id: &str,
    image: &str,
    hosts: &[String],
    ready_timeout: Duration,
    made: &mut Made,
) -> Result<Built, BackendError> {
    let private_name = format!("context-yield-net-{:032x}", rand::random::<u128>());
    let outside_name = format!("context-yield-out-{:032x}", rand::random::<u128>());
    let private = daemon
        .create_network(private_network_body(&private_name, run_id))
        .await?;
    made.networks.push(private.clone());
    let outside = daemon
        .create_network(outside_network_body(&outside_name, run_id))
        .await?;
    made.networks.push(outside.clone());

    let relay = daemon
        .create_container(relay_body(&outside, run_id, hosts))
        .await?;
    made.containers.push(relay.clone());
    daemon
        .connect_network(&private, &relay, RELAY_ALIAS)
        .await?;
    daemon.start_relay(&relay).await?;
    wait_until_ready(daemon, &relay, ready_timeout).await?;

    let assistant = daemon
        .create_container(assistant_body(image, &private, run_id))
        .await?;
    made.containers.push(assistant.clone());
    daemon.start_assistant(&assistant).await?;
    Ok(Built {
        relay,
        assistant,
        private,
        outside,
    })
}

async fn wait_until_ready(
    daemon: &dyn RelayDaemon,
    relay: &str,
    timeout: Duration,
) -> Result<(), BackendError> {
    let start = Instant::now();
    loop {
        if daemon.relay_ready(relay).await? {
            return Ok(());
        }
        if start.elapsed() >= timeout {
            return Err(BackendError::Network(
                "the network relay did not become ready in time".to_owned(),
            ));
        }
        tokio::time::sleep(READY_POLL).await;
    }
}

fn labels(run_id: &str) -> HashMap<String, String> {
    HashMap::from([
        (RUN_LABEL.to_owned(), run_id.to_owned()),
        (NETWORK_LABEL.to_owned(), "1".to_owned()),
    ])
}

/// No route out at all: Docker `internal`, and no gateway address.
fn private_network_body(name: &str, run_id: &str) -> NetworkCreateRequest {
    NetworkCreateRequest {
        name: name.to_owned(),
        driver: Some("bridge".to_owned()),
        internal: Some(true),
        enable_ipv4: Some(true),
        enable_ipv6: Some(false),
        attachable: Some(false),
        options: Some(HashMap::from([
            (
                "com.docker.network.bridge.gateway_mode_ipv4".to_owned(),
                "isolated".to_owned(),
            ),
            (
                "com.docker.network.bridge.gateway_mode_ipv6".to_owned(),
                "isolated".to_owned(),
            ),
        ])),
        labels: Some(labels(run_id)),
        ..Default::default()
    }
}

/// An ordinary bridge that only the relay is attached to.
fn outside_network_body(name: &str, run_id: &str) -> NetworkCreateRequest {
    NetworkCreateRequest {
        name: name.to_owned(),
        driver: Some("bridge".to_owned()),
        internal: Some(false),
        enable_ipv4: Some(true),
        enable_ipv6: Some(false),
        attachable: Some(false),
        labels: Some(labels(run_id)),
        ..Default::default()
    }
}

fn endpoint(network: &str) -> NetworkingConfig {
    NetworkingConfig {
        endpoints_config: Some(HashMap::from([(
            network.to_owned(),
            EndpointSettings::default(),
        )])),
    }
}

fn relay_body(outside: &str, run_id: &str, hosts: &[String]) -> ContainerCreateBody {
    let mut cmd: Vec<String> = [
        "/usr/local/bin/python3",
        "-I",
        "-c",
        BOOT,
        "--listen",
        &format!("0.0.0.0:{RELAY_PORT}"),
    ]
    .map(str::to_owned)
    .to_vec();
    for host in hosts {
        cmd.push("--allow".to_owned());
        cmd.push(host.clone());
    }
    ContainerCreateBody {
        image: Some(RELAY_IMAGE.to_owned()),
        entrypoint: Some(vec![]),
        cmd: Some(cmd),
        user: Some(USER.to_owned()),
        env: Some(vec![
            PATH_ENV.to_owned(),
            format!("CTXY_RELAY_SOURCE={RELAY_SCRIPT}"),
        ]),
        labels: Some(HashMap::from([(RUN_LABEL.to_owned(), run_id.to_owned())])),
        network_disabled: Some(false),
        networking_config: Some(endpoint(outside)),
        host_config: Some(HostConfig {
            network_mode: Some(outside.to_owned()),
            cap_drop: Some(vec!["ALL".to_owned()]),
            security_opt: Some(vec!["no-new-privileges".to_owned()]),
            pids_limit: Some(RELAY_PIDS_LIMIT),
            memory: Some(RELAY_MEMORY_BYTES),
            memory_swap: Some(RELAY_MEMORY_BYTES),
            readonly_rootfs: Some(true),
            tmpfs: Some(HashMap::from([(
                "/tmp".to_owned(),
                "rw,noexec,nosuid,nodev,size=8m,uid=65534,gid=65534,mode=0700".to_owned(),
            )])),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The ordinary trial container, joined to the private network only, with the
/// relay as its HTTPS proxy.
fn assistant_body(image: &str, private: &str, run_id: &str) -> ContainerCreateBody {
    let mut body = container_body(image, run_id);
    let proxy = format!("http://{RELAY_ALIAS}:{RELAY_PORT}");
    body.network_disabled = Some(false);
    body.env = Some(vec![
        PATH_ENV.to_owned(),
        format!("HTTPS_PROXY={proxy}"),
        format!("https_proxy={proxy}"),
    ]);
    body.networking_config = Some(endpoint(private));
    body.host_config
        .as_mut()
        .expect("base host config")
        .network_mode = Some(private.to_owned());
    body
}

/// An assistant container plus the relay, networks and cleanup that go with it.
struct NetworkedSandbox {
    inner: DockerSandbox,
    daemon: Arc<dyn RelayDaemon>,
    built: Built,
}

#[async_trait]
impl Sandbox for NetworkedSandbox {
    fn work_dir(&self) -> &str {
        self.inner.work_dir()
    }

    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        self.inner.put_files(files).await
    }

    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        self.inner.exec(inv, timeout).await
    }

    async fn network_evidence(&mut self) -> Result<Option<NetworkEvidence>, BackendError> {
        let output = self.daemon.stop_relay(&self.built.relay).await?;
        parse_summary(&output)
            .map(Some)
            .map_err(|error| BackendError::Network(error.to_string()))
    }

    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        let made = Made {
            containers: vec![self.built.relay.clone(), self.built.assistant.clone()],
            networks: vec![self.built.outside.clone(), self.built.private.clone()],
        };
        if made.remove_all(self.daemon.as_ref()).await {
            return Err(BackendError::Network(
                "removing a trial's relay, containers or networks failed".to_owned(),
            ));
        }
        Ok(())
    }
}

struct RelayDocker(Docker);

#[async_trait]
impl RelayDaemon for RelayDocker {
    async fn create_network(&self, body: NetworkCreateRequest) -> Result<String, BackendError> {
        self.0
            .create_network(body)
            .await
            .map(|network| network.id)
            .map_err(docker_err("create relay network"))
    }

    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError> {
        self.0
            .create_container(None, body)
            .await
            .map(|container| container.id)
            .map_err(docker_err("create relay container"))
    }

    async fn connect_network(
        &self,
        network: &str,
        container: &str,
        alias: &str,
    ) -> Result<(), BackendError> {
        self.0
            .connect_network(
                network,
                NetworkConnectRequest {
                    container: container.to_owned(),
                    endpoint_config: Some(EndpointSettings {
                        aliases: Some(vec![alias.to_owned()]),
                        ..Default::default()
                    }),
                },
            )
            .await
            .map_err(docker_err("connect relay network"))
    }

    async fn start_relay(&self, id: &str) -> Result<(), BackendError> {
        self.0
            .start_container(id, None)
            .await
            .map_err(docker_err("start relay"))
    }

    async fn start_assistant(&self, id: &str) -> Result<(), BackendError> {
        prepare_started(&self.0, id).await
    }

    async fn relay_ready(&self, id: &str) -> Result<bool, BackendError> {
        let state = self
            .0
            .inspect_container(id, None)
            .await
            .map_err(docker_err("inspect relay"))?
            .state;
        if state.and_then(|s| s.running) != Some(true) {
            return Err(BackendError::Network(
                "the network relay stopped before it was ready".to_owned(),
            ));
        }
        let (_, stderr) = self.logs(id).await?;
        Ok(stderr.contains("CTXY-RELAY-READY") || stderr.contains("CTXY-GATE-READY"))
    }

    async fn stop_relay(&self, id: &str) -> Result<String, BackendError> {
        let signal = KillContainerOptionsBuilder::default()
            .signal("SIGTERM")
            .build();
        // An already-exited relay answers with a conflict; its logs are still there.
        let _ = self.0.kill_container(id, Some(signal)).await;
        let start = Instant::now();
        loop {
            let running = self
                .0
                .inspect_container(id, None)
                .await
                .map_err(docker_err("inspect relay"))?
                .state
                .and_then(|s| s.running);
            if running != Some(true) {
                break;
            }
            if start.elapsed() >= STOP_TIMEOUT {
                let _ = self.0.kill_container(id, None).await;
                return Err(BackendError::Network(
                    "the network relay did not stop in time".to_owned(),
                ));
            }
            tokio::time::sleep(READY_POLL).await;
        }
        Ok(self.logs(id).await?.0)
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
            Err(error) => Err(docker_err("remove relay network")(error)),
        }
    }

    async fn sweep_networks(&self, run_id: &str) -> Result<(), BackendError> {
        let filters = HashMap::from([(
            "label",
            vec![
                format!("{RUN_LABEL}={run_id}"),
                format!("{NETWORK_LABEL}=1"),
            ],
        )]);
        let options = ListNetworksOptionsBuilder::default()
            .filters(&filters)
            .build();
        let networks = self
            .0
            .list_networks(Some(options))
            .await
            .map_err(docker_err("list relay networks"))?;
        let mut error = None;
        for id in networks.into_iter().filter_map(|network| network.id) {
            if let Err(failure) = self.remove_network(&id).await {
                error.get_or_insert(failure);
            }
        }
        error.map_or(Ok(()), Err)
    }
}

impl RelayDocker {
    /// The relay's (stdout, stderr), each capped.
    async fn logs(&self, id: &str) -> Result<(String, String), BackendError> {
        let options = LogsOptionsBuilder::default()
            .stdout(true)
            .stderr(true)
            .build();
        let mut stream = self.0.logs(id, Some(options));
        let (mut out, mut err) = (Vec::new(), Vec::new());
        while let Some(item) = stream.next().await {
            match item.map_err(docker_err("read relay logs"))? {
                LogOutput::StdOut { message } if out.len() < MAX_LOG_BYTES => {
                    out.extend_from_slice(&message);
                }
                LogOutput::StdErr { message } if err.len() < MAX_LOG_BYTES => {
                    err.extend_from_slice(&message);
                }
                _ => {}
            }
        }
        Ok((
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        ))
    }
}

#[cfg(test)]
mod tests;
