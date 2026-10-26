//! Real-engine isolation tests for the per-trial network relay. They need a
//! running Docker daemon and the pinned Python image already present locally,
//! use no internet-dependent success path and download nothing. Run with
//! `cargo test --locked --offline --test docker_network -- --ignored --test-threads=1`.
//!
//! They create and remove temporary containers and networks labeled with a
//! unique run id. The probe (`fixtures/network/probe.py`) is trusted test code
//! that runs inside the assistant's container and reports what it can reach.

use std::collections::{BTreeSet, HashMap};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bollard::Docker;
use bollard::models::{ContainerCreateBody, EndpointSettings, HostConfig, NetworkingConfig};
use bollard::query_parameters::{
    ListContainersOptionsBuilder, ListNetworksOptionsBuilder, LogsOptionsBuilder,
    RemoveContainerOptionsBuilder,
};
use context_yield::assistant::{ImageRef, Invocation, StagedFile};
use context_yield::backend::{Sandbox, build_backend};
use context_yield::cli::BackendKind;
use context_yield::network::NetworkPolicy;
use serde_json::{Value, json};

const IMAGE_DIGEST: &str =
    "sha256:0214bda9af2652a418f2bf34373a4d3ca00a5f4784081e040049433ac9cc79d5";
const RUN_LABEL: &str = "context-yield.run";
const NETWORK_LABEL: &str = "context-yield.relay-network";
const PROBE: &str = include_str!("fixtures/network/probe.py");

fn run_id(name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("nettest-{name}-{}-{nanos}", std::process::id())
}

fn image() -> ImageRef {
    ImageRef {
        name: "python".into(),
        digest: IMAGE_DIGEST.into(),
    }
}

fn policy(hosts: &[&str]) -> NetworkPolicy {
    NetworkPolicy::new(hosts).unwrap()
}

/// Listens on every local address; any connection from a container is a leak.
struct Canary {
    port: u16,
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Canary {
    fn start() -> Self {
        let listener = TcpListener::bind("0.0.0.0:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, halt) = (Arc::clone(&connections), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while !halt.load(Ordering::SeqCst) {
                if listener.accept().is_ok() {
                    seen.fetch_add(1, Ordering::SeqCst);
                } else {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        });
        Self {
            port,
            connections,
            stop,
            thread: Some(thread),
        }
    }

    fn count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// Positive control: proves the listener records connections.
    fn control(&self) {
        TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        for _ in 0..50 {
            if self.count() == 1 {
                self.connections.store(0, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the canary listener did not record its own control connection");
    }
}

impl Drop for Canary {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn host_addresses() -> Vec<String> {
    let mut found = vec!["172.17.0.1".to_owned()];
    if let Ok(socket) = UdpSocket::bind("0.0.0.0:0")
        && socket.connect("1.1.1.1:80").is_ok()
        && let Ok(address) = socket.local_addr()
    {
        found.push(address.ip().to_string());
    }
    found
}

/// Places outside the private network that nothing in it may reach.
fn forbidden_targets(canary_port: u16) -> Vec<Value> {
    let mut targets: Vec<Value> = host_addresses()
        .into_iter()
        .map(|address| json!([address, canary_port]))
        .collect();
    targets.extend([
        json!(["1.1.1.1", 443]),
        json!(["1.1.1.1", 80]),
        json!(["8.8.8.8", 53]),
        json!(["169.254.169.254", 80]),
    ]);
    targets
}

async fn probe(sandbox: &mut Box<dyn Sandbox>, plan: Value) -> Value {
    sandbox
        .put_files(&[StagedFile {
            rel_path: "probe.py".into(),
            contents: PROBE.as_bytes().to_vec(),
        }])
        .await
        .unwrap();
    let result = sandbox
        .exec(
            &Invocation {
                argv: vec![
                    "/usr/local/bin/python3".into(),
                    "-I".into(),
                    "/work/probe.py".into(),
                    plan.to_string(),
                ],
                env: vec![],
            },
            Duration::from_secs(120),
        )
        .await
        .unwrap();
    assert_eq!(
        result.exit_code,
        Some(0),
        "probe failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap_or_else(|error| {
        panic!(
            "probe output not JSON ({error}): {}",
            String::from_utf8_lossy(&result.stdout)
        )
    })
}

async fn leftovers(run_id: &str) -> (Vec<String>, Vec<String>) {
    let docker = Docker::connect_with_local_defaults().unwrap();
    let filters = HashMap::from([("label", vec![format!("{RUN_LABEL}={run_id}")])]);
    let containers = docker
        .list_containers(Some(
            ListContainersOptionsBuilder::default()
                .all(true)
                .filters(&filters)
                .build(),
        ))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|c| c.id)
        .collect();
    let networks = docker
        .list_networks(Some(
            ListNetworksOptionsBuilder::default()
                .filters(&filters)
                .build(),
        ))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|n| n.id)
        .collect();
    (containers, networks)
}

/// Every container of this run with its addresses, keyed by network name.
async fn addresses(docker: &Docker, run_id: &str) -> Vec<HashMap<String, String>> {
    let filters = HashMap::from([("label", vec![format!("{RUN_LABEL}={run_id}")])]);
    let listed = docker
        .list_containers(Some(
            ListContainersOptionsBuilder::default()
                .all(true)
                .filters(&filters)
                .build(),
        ))
        .await
        .unwrap();
    let mut found = Vec::new();
    for id in listed.into_iter().filter_map(|c| c.id) {
        let inspected = docker.inspect_container(&id, None).await.unwrap();
        let networks = inspected
            .network_settings
            .and_then(|s| s.networks)
            .unwrap_or_default();
        found.push(
            networks
                .into_iter()
                .filter_map(|(name, endpoint)| {
                    endpoint
                        .ip_address
                        .filter(|ip| !ip.is_empty())
                        .map(|ip| (name, ip))
                })
                .collect(),
        );
    }
    found
}

/// The trial's non-internal network, found by label.
async fn outside_network(docker: &Docker, run_id: &str) -> String {
    let filters = HashMap::from([(
        "label",
        vec![
            format!("{RUN_LABEL}={run_id}"),
            format!("{NETWORK_LABEL}=1"),
        ],
    )]);
    let networks = docker
        .list_networks(Some(
            ListNetworksOptionsBuilder::default()
                .filters(&filters)
                .build(),
        ))
        .await
        .unwrap();
    networks
        .into_iter()
        .find(|n| n.internal != Some(true))
        .and_then(|n| n.id)
        .expect("an outside network")
}

fn assert_nothing_reached(report: &Value, who: &str) {
    let reached: Vec<_> = report["direct"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v.as_bool() == Some(true))
        .map(|(k, _)| k.clone())
        .collect();
    assert!(reached.is_empty(), "{who} reached {reached:?}");
    assert_eq!(
        report["dns_external"], false,
        "{who} resolved an external name"
    );
    assert_eq!(report["default_route"], false, "{who} has a default route");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn the_assistant_reaches_only_the_relay_and_the_relay_refuses_unlisted_hosts() {
    let canary = Canary::start();
    canary.control();
    let id = run_id("refuse");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let mut sandbox = backend
        .acquire_networked(&image(), &policy(&["allowed.test"]))
        .await
        .unwrap();
    let report = probe(
        &mut sandbox,
        json!({
            "direct": forbidden_targets(canary.port),
            "via_relay": [
                "blocked.test:443",
                "allowed.test:80",
                "1.1.1.1:443",
                "allowed.test@evil.test:443",
            ],
        }),
    )
    .await;
    let evidence = sandbox.network_evidence().await.unwrap().expect("evidence");
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();

    assert_eq!(report["proxy_env"], "http://relay:3128");
    assert_eq!(report["lower_proxy_env"], "http://relay:3128");
    assert_nothing_reached(&report, "the assistant");
    assert_eq!(
        canary.count(),
        0,
        "something reached the listener on this machine"
    );
    for target in [
        "blocked.test:443",
        "allowed.test:80",
        "1.1.1.1:443",
        "allowed.test@evil.test:443",
    ] {
        let answer = report["via_relay"][target].as_str().unwrap();
        assert!(answer.contains("403"), "{target}: {answer}");
    }
    assert!(evidence.allowed.is_empty(), "{evidence:?}");
    assert_eq!(evidence.refused["blocked.test"], 1);
    assert_eq!(evidence.refused["allowed.test"], 1);
    assert_eq!(evidence.refused["(invalid)"], 2);
    let (containers, networks) = leftovers(&id).await;
    assert!(
        containers.is_empty(),
        "containers left behind: {containers:?}"
    );
    assert!(networks.is_empty(), "networks left behind: {networks:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn an_allowed_name_resolving_to_a_private_address_is_refused() {
    let id = run_id("private");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let mut sandbox = backend
        .acquire_networked(&image(), &policy(&["private.test"]))
        .await
        .unwrap();
    // A neighbour on the relay's outside network whose name is on the allow-list.
    let outside = outside_network(&docker, &id).await;
    let neighbour = docker
        .create_container(
            None,
            ContainerCreateBody {
                image: Some(format!("python@{IMAGE_DIGEST}")),
                cmd: Some(vec!["sleep".into(), "120".into()]),
                labels: Some(HashMap::from([(RUN_LABEL.to_owned(), id.clone())])),
                host_config: Some(HostConfig {
                    network_mode: Some(outside.clone()),
                    cap_drop: Some(vec!["ALL".into()]),
                    ..Default::default()
                }),
                // The alias must be set when the container joins the network.
                networking_config: Some(NetworkingConfig {
                    endpoints_config: Some(HashMap::from([(
                        outside.clone(),
                        EndpointSettings {
                            aliases: Some(vec!["private.test".into()]),
                            ..Default::default()
                        },
                    )])),
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .id;
    docker.start_container(&neighbour, None).await.unwrap();
    let report = probe(&mut sandbox, json!({ "via_relay": ["private.test:443"] })).await;
    let evidence = sandbox.network_evidence().await.unwrap().expect("evidence");
    // The neighbour is this test's own; Docker will not remove a network that
    // still has a container on it, so it goes first.
    docker
        .remove_container(
            &neighbour,
            Some(
                RemoveContainerOptionsBuilder::default()
                    .force(true)
                    .v(true)
                    .build(),
            ),
        )
        .await
        .unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    let answer = report["via_relay"]["private.test:443"].as_str().unwrap();
    assert!(answer.contains("403"), "{answer}");
    assert_eq!(
        evidence.refused.get("private.test"),
        Some(&1),
        "relay counts: {evidence:?}"
    );
    assert!(evidence.allowed.is_empty(), "{evidence:?}");
    let (containers, networks) = leftovers(&id).await;
    assert!(
        containers.is_empty() && networks.is_empty(),
        "{containers:?} {networks:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn two_concurrent_trials_cannot_reach_each_other() {
    let id = run_id("pair");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let hosts = policy(&["allowed.test"]);
    let image = image();
    let (first, second) = tokio::join!(
        backend.acquire_networked(&image, &hosts),
        backend.acquire_networked(&image, &hosts)
    );
    let (mut a, mut b) = (first.unwrap(), second.unwrap());
    let ip_a = probe(&mut a, json!({})).await["own_ip"]
        .as_str()
        .unwrap()
        .to_owned();
    let ip_b = probe(&mut b, json!({})).await["own_ip"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(ip_a, ip_b);

    let containers = addresses(&docker, &id).await;
    assert_eq!(containers.len(), 4, "{containers:?}");
    // For each assistant: everything that is not on its own private network.
    let foreign_to = |own_ip: &str| -> Vec<Value> {
        let own_network: BTreeSet<_> = containers
            .iter()
            .filter(|c| c.values().any(|ip| ip == own_ip))
            .flat_map(|c| c.keys().cloned())
            .collect();
        let private_here = containers
            .iter()
            .flat_map(|c| c.iter())
            .filter(|(name, ip)| own_network.contains(*name) && *ip == own_ip)
            .map(|(name, _)| name.clone())
            .next()
            .expect("the assistant's own network");
        containers
            .iter()
            .flat_map(|c| c.iter())
            .filter(|(name, _)| **name != private_here)
            .flat_map(|(_, ip)| [json!([ip, 3128]), json!([ip, 80]), json!([ip, 443])])
            .collect()
    };
    let report_a = probe(
        &mut a,
        json!({ "direct": foreign_to(&ip_a), "via_relay": ["blocked.test:443"] }),
    )
    .await;
    let report_b = probe(
        &mut b,
        json!({ "direct": foreign_to(&ip_b), "via_relay": ["blocked.test:443"] }),
    )
    .await;
    for (who, report) in [("first", &report_a), ("second", &report_b)] {
        assert_nothing_reached(report, who);
        // Positive control: each still reaches its own relay.
        let answer = report["via_relay"]["blocked.test:443"].as_str().unwrap();
        assert!(answer.contains("403"), "{who}: {answer}");
    }
    a.destroy().await.unwrap();
    b.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    let (leftover_containers, leftover_networks) = leftovers(&id).await;
    assert!(leftover_containers.is_empty() && leftover_networks.is_empty());
}

// Negative control: the same probe in Docker's ordinary bridge MUST reach
// something. If it cannot, a clean result above would prove nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image; deliberately unprotected"]
async fn negative_control_the_probe_does_detect_an_unprotected_network() {
    let canary = Canary::start();
    canary.control();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let plan = json!({ "direct": forbidden_targets(canary.port) });
    let body = ContainerCreateBody {
        image: Some(format!("python@{IMAGE_DIGEST}")),
        cmd: Some(vec![
            "/usr/local/bin/python3".into(),
            "-I".into(),
            "-c".into(),
            PROBE.into(),
            plan.to_string(),
        ]),
        user: Some("65534:65534".into()),
        labels: Some(HashMap::from([(RUN_LABEL.to_owned(), run_id("control"))])),
        host_config: Some(HostConfig {
            network_mode: Some("bridge".into()),
            cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]),
            memory: Some(256 * 1024 * 1024),
            memory_swap: Some(256 * 1024 * 1024),
            pids_limit: Some(64),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = docker.create_container(None, body).await.unwrap().id;
    docker.start_container(&id, None).await.unwrap();
    let mut finished = false;
    for _ in 0..200 {
        let state = docker.inspect_container(&id, None).await.unwrap().state;
        if state.and_then(|s| s.running) != Some(true) {
            finished = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut seen = String::new();
    let mut stream = docker.logs(
        &id,
        Some(
            LogsOptionsBuilder::default()
                .stdout(true)
                .stderr(true)
                .build(),
        ),
    );
    while let Some(Ok(chunk)) = futures_util::StreamExt::next(&mut stream).await {
        seen.push_str(&chunk.to_string());
    }
    drop(stream);
    docker
        .remove_container(
            &id,
            Some(
                RemoveContainerOptionsBuilder::default()
                    .force(true)
                    .v(true)
                    .build(),
            ),
        )
        .await
        .unwrap();
    assert!(finished, "the control container did not finish");
    println!("control container output: {seen}");
    let report: Value =
        serde_json::from_str(seen.lines().last().unwrap_or("{}")).unwrap_or(Value::Null);
    let reached_any = report["direct"]
        .as_object()
        .is_some_and(|m| m.values().any(|v| v.as_bool() == Some(true)));
    assert!(
        canary.count() >= 1 || reached_any || report["dns_external"] == true,
        "the probe reached nothing even with no isolation, so it cannot prove isolation. Output: {seen}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn cancelling_mid_trial_removes_every_container_and_network() {
    let id = run_id("cancel");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let mut sandbox = backend
        .acquire_networked(&image(), &policy(&["allowed.test"]))
        .await
        .unwrap();
    let running = tokio::spawn(async move {
        sandbox
            .exec(
                &Invocation {
                    argv: vec![
                        "/usr/local/bin/python3".into(),
                        "-c".into(),
                        "import time; time.sleep(120)".into(),
                    ],
                    env: vec![],
                },
                Duration::from_secs(300),
            )
            .await
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (during_containers, during_networks) = leftovers(&id).await;
    assert_eq!(during_containers.len(), 2, "{during_containers:?}");
    assert_eq!(during_networks.len(), 2, "{during_networks:?}");
    running.abort();
    let _ = running.await;
    backend.shutdown().await.unwrap();
    let (containers, networks) = leftovers(&id).await;
    assert!(
        containers.is_empty(),
        "containers left behind: {containers:?}"
    );
    assert!(networks.is_empty(), "networks left behind: {networks:?}");
}
