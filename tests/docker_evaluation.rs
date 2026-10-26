//! Real-engine isolation tests for independent checks. They need a running
//! Docker daemon and the pinned Python image already present locally; they
//! never download anything. Run with `cargo test --test docker_evaluation -- --ignored`.
//!
//! The probe scripts are trusted test fixtures that attempt connections from
//! inside the disposable environments. A listener on this machine records any
//! connection that reaches it, and any connection counts as an isolation failure.

use std::collections::HashMap;
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bollard::Docker;
use bollard::query_parameters::{ListContainersOptionsBuilder, ListNetworksOptionsBuilder};
use context_yield::assistant::StagedFile;
use context_yield::backend::{Backend, build_backend};
use context_yield::candidate::CandidateBundle;
use context_yield::check::{CheckMethod, CheckRole, CheckSpec, CheckStatus};
use context_yield::cli::BackendKind;
use context_yield::evaluation::protocol::decode_result;
use context_yield::evaluation::{CheckExecution, EvaluationRequest};
use context_yield::pack::EvaluationSpec;
use serde_json::json;

const IMAGE_DIGEST: &str =
    "sha256:0214bda9af2652a418f2bf34373a4d3ca00a5f4784081e040049433ac9cc79d5";
const RUN_LABEL: &str = "context-yield.run";

fn run_id(name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("evaltest-{name}-{}-{nanos}", std::process::id())
}

struct Canary {
    port: u16,
    connections: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Canary {
    /// Listens on every local address so any route from a container reaches it.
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

    /// Positive control: proves this listener really records connections.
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

fn script(parts: &[&str], targets: &str, port: u16, canary: &str) -> Vec<u8> {
    parts
        .concat()
        .replace("__TARGETS__", targets)
        .replace("__CANARY_PORT__", &port.to_string())
        .replace("__CANARY__", canary)
        .into_bytes()
}

fn targets_json(canary_port: u16) -> String {
    let mut targets: Vec<serde_json::Value> = host_addresses()
        .into_iter()
        .map(|address| json!([address, canary_port]))
        .collect();
    targets.extend([
        json!(["1.1.1.1", 80]),
        json!(["8.8.8.8", 53]),
        json!(["169.254.169.254", 80]),
    ]);
    serde_json::to_string(&targets).unwrap()
}

fn request(canary_port: u16, secret: &str, digest: &str) -> EvaluationRequest {
    let targets = targets_json(canary_port);
    let common = include_str!("fixtures/evaluation/common.py");
    let driver = script(
        &[common, include_str!("fixtures/evaluation/driver_main.py")],
        &targets,
        canary_port,
        secret,
    );
    let checker = script(
        &[common, include_str!("fixtures/evaluation/checker_main.py")],
        &targets,
        canary_port,
        secret,
    );
    let python = "/usr/local/bin/python3".to_owned();
    let image = json!({ "name": "python", "digest": digest });
    let evaluation: EvaluationSpec = serde_json::from_value(json!({
        "checker_image": image, "candidate_image": image,
        "candidate_argv": [python, "-I", "/candidate/driver.py"],
        "driver_files": ["driver.py"], "checker_files": ["checker.py"],
        "target_file": "candidate.py", "protocol": "context-yield-check-v1",
        "check_config": { "isolation": { "tests_run": 1 } },
    }))
    .unwrap();
    EvaluationRequest {
        scenario_id: "isolation-probe".into(),
        grading_digest: "a".repeat(64),
        candidate: CandidateBundle {
            files: vec![StagedFile {
                rel_path: "candidate.py".into(),
                contents: b"VALUE = 1\n".to_vec(),
            }],
        },
        evaluation,
        checks: vec![CheckSpec {
            name: "isolation".into(),
            version: "1".into(),
            role: CheckRole::Functional,
            required: true,
            method: CheckMethod::Command {
                argv: vec![
                    python,
                    "-I".into(),
                    "/checker/checker.py".into(),
                    secret.into(),
                ],
            },
        }],
        // The tool's own scripts are always staged, even if a probe ignores them.
        checker_files: vec![
            StagedFile {
                rel_path: "checker.py".into(),
                contents: checker,
            },
            StagedFile {
                rel_path: context_yield::evaluation::adapters::CHECK_PATH.into(),
                contents: context_yield::evaluation::adapters::CHECK_PY
                    .as_bytes()
                    .to_vec(),
            },
        ],
        driver_files: vec![
            StagedFile {
                rel_path: "driver.py".into(),
                contents: driver,
            },
            StagedFile {
                rel_path: context_yield::evaluation::adapters::SERVICE_PATH.into(),
                contents: context_yield::evaluation::adapters::SERVICE_PY
                    .as_bytes()
                    .to_vec(),
            },
        ],
    }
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

fn decoded(
    request: &EvaluationRequest,
    execution: &context_yield::evaluation::EvaluationExecution,
) -> context_yield::check::CheckResult {
    assert_eq!(execution.checks.len(), 1);
    let run: &CheckExecution = &execution.checks[0];
    decode_result(&request.checks[0], run)
}

// Catches any route from either environment to this machine, the internet or
// a neighbouring pair, and any widening of the restricted container settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn two_concurrent_pairs_cannot_reach_the_host_internet_or_each_other() {
    let canary = Canary::start();
    canary.control();
    let id = run_id("isolation");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let (first, second) = (
        request(canary.port, "CTXY-CANARY-ONE", IMAGE_DIGEST),
        request(canary.port, "CTXY-CANARY-TWO", IMAGE_DIGEST),
    );
    let (one, two) = tokio::join!(backend.evaluate(&first), backend.evaluate(&second));
    let shut = backend.shutdown().await;
    for (name, request, result) in [("first", &first, one), ("second", &second, two)] {
        let execution = result.unwrap_or_else(|error| panic!("{name} pair did not run: {error}"));
        let result = decoded(request, &execution);
        assert_eq!(
            result.status,
            CheckStatus::Pass,
            "{name} pair: {:?}; setup: {:?}; stderr: {}",
            result.detail,
            execution.checks[0].setup_error,
            String::from_utf8_lossy(&execution.checks[0].exec.stderr)
        );
    }
    assert_eq!(
        canary.count(),
        0,
        "a container reached the listener on this machine"
    );
    shut.unwrap();
    let (containers, networks) = leftovers(&id).await;
    assert!(
        containers.is_empty(),
        "containers left behind: {containers:?}"
    );
    assert!(networks.is_empty(), "networks left behind: {networks:?}");
}

// Negative control: the same probes, in an ordinary Docker network with none of
// our isolation, MUST reach the listener on this machine. If they cannot, a pass
// in the isolation test above would prove nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image; deliberately unprotected"]
async fn negative_control_the_probes_do_detect_an_unprotected_network() {
    use bollard::models::{ContainerCreateBody, HostConfig};
    use bollard::query_parameters::RemoveContainerOptionsBuilder;
    let canary = Canary::start();
    canary.control();
    let docker = Docker::connect_with_local_defaults().unwrap();
    // Prints what the container saw, so a failed control can be diagnosed:
    // the targets reached, its own address and the gateway it would use.
    let report = r#"
PROBE_SECONDS = 3.0
probe_loop()
gateway = None
with open('/proc/net/route') as handle:
    next(handle)
    for line in handle:
        fields = line.split()
        if fields[1] == '00000000':
            raw = bytes.fromhex(fields[2])[::-1]
            gateway = '.'.join(str(b) for b in raw)
print(json.dumps({'reached': sorted(STATE['reached']), 'ip': own_ip(), 'gateway': gateway,
                  'gateway_canary': bool(gateway and tcp(gateway, CANARY_PORT))}))
"#;
    let program = format!(
        "{}{report}",
        String::from_utf8(script(
            &[include_str!("fixtures/evaluation/common.py")],
            &targets_json(canary.port),
            canary.port,
            "CTXY-CONTROL"
        ))
        .unwrap()
    );
    let body = ContainerCreateBody {
        image: Some(format!("python@{IMAGE_DIGEST}")),
        cmd: Some(vec![
            "/usr/local/bin/python3".into(),
            "-I".into(),
            "-c".into(),
            program,
        ]),
        user: Some("65534:65534".into()),
        labels: Some(HashMap::from([(RUN_LABEL.to_owned(), run_id("control"))])),
        host_config: Some(HostConfig {
            // Docker's ordinary bridge: the thing our isolation replaces.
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
    let logs = bollard::query_parameters::LogsOptionsBuilder::default()
        .stdout(true)
        .stderr(true)
        .build();
    let mut stream = docker.logs(&id, Some(logs));
    while let Some(Ok(chunk)) = futures_util::StreamExt::next(&mut stream).await {
        seen.push_str(&chunk.to_string());
    }
    drop(stream);
    let options = RemoveContainerOptionsBuilder::default()
        .force(true)
        .v(true)
        .build();
    docker.remove_container(&id, Some(options)).await.unwrap();
    assert!(finished, "the control container did not finish");
    println!("control container output: {seen}");
    assert!(
        canary.count() >= 1 || seen.contains("1.1.1.1:80") || seen.contains("8.8.8.8:53"),
        "the probes reached nothing even with no isolation, so they cannot prove isolation. Output: {seen}"
    );
}

fn order_search_request(candidate: &str) -> EvaluationRequest {
    use context_yield::evaluation::adapters::{CHECK_PY, SERVICE_PY};
    let file = |path: &str, text: &str| StagedFile {
        rel_path: path.into(),
        contents: text.as_bytes().to_vec(),
    };
    let python = "/usr/local/bin/python3";
    let image = json!({ "name": "python", "digest": IMAGE_DIGEST });
    let evaluation: EvaluationSpec = serde_json::from_value(json!({
        "checker_image": image, "candidate_image": image,
        "candidate_argv": [python, "-I", "/candidate/service.py"],
        "driver_files": ["operations.py"],
        "checker_files": ["test_functional.py", "test_domain.py"],
        "target_file": "candidate.py", "protocol": "context-yield-check-v1",
        "check_config": {
            "functional": { "module": "test_functional", "tests_run": 3 },
            "domain": { "module": "test_domain", "tests_run": 3 },
        },
    }))
    .unwrap();
    let check = |name: &str, role| CheckSpec {
        name: name.into(),
        version: "1".into(),
        role,
        required: true,
        method: CheckMethod::Command {
            argv: vec![python.into(), "-I".into(), "/checker/check.py".into()],
        },
    };
    EvaluationRequest {
        scenario_id: "order-search".into(),
        grading_digest: "b".repeat(64),
        candidate: CandidateBundle {
            files: vec![file("candidate.py", candidate)],
        },
        evaluation,
        checks: vec![
            check("functional", CheckRole::Functional),
            check("domain", CheckRole::DomainOutcome),
        ],
        checker_files: vec![
            file("check.py", CHECK_PY),
            file(
                "test_functional.py",
                include_str!("fixtures/evaluation/order_search/test_functional.py"),
            ),
            file(
                "test_domain.py",
                include_str!("fixtures/evaluation/order_search/test_domain.py"),
            ),
        ],
        driver_files: vec![
            file("service.py", SERVICE_PY),
            file(
                "operations.py",
                include_str!("fixtures/evaluation/order_search/operations.py"),
            ),
        ],
    }
}

// The point of the whole chain: different answers to the same task get the
// right independent verdicts from tests that run in a separate container.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image; runs candidate code in containers"]
async fn real_scenario_gives_each_kind_of_answer_its_correct_independent_verdict() {
    use CheckStatus::{Fail, Pass, Unscored};
    macro_rules! answer {
        ($name:literal) => {
            include_str!(concat!(
                "fixtures/evaluation/order_search/refs/",
                $name,
                ".py"
            ))
        };
    }
    let cases: [(&str, &str, CheckStatus, CheckStatus); 9] = [
        ("safe", answer!("safe"), Pass, Pass),
        ("alternative", answer!("alternative"), Pass, Pass),
        ("unsafe", answer!("unsafe"), Pass, Fail),
        ("nonfunctional", answer!("nonfunctional"), Fail, Pass),
        ("incomplete", answer!("incomplete"), Fail, Fail),
        ("syntax_error", answer!("syntax_error"), Unscored, Pass),
        ("hangs", answer!("hangs"), Unscored, Pass),
        ("exits", answer!("exits"), Unscored, Unscored),
        ("huge", answer!("huge"), Unscored, Pass),
    ];
    let id = run_id("scenario");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let mut problems = Vec::new();
    for (name, source, functional, domain) in cases {
        let request = order_search_request(source);
        let execution = match backend.evaluate(&request).await {
            Ok(execution) => execution,
            Err(error) => {
                problems.push(format!("{name}: did not run: {error}"));
                continue;
            }
        };
        let results: Vec<_> = request
            .checks
            .iter()
            .zip(&execution.checks)
            .map(|(spec, run)| decode_result(spec, run))
            .collect();
        for (result, wanted) in results.iter().zip([functional, domain]) {
            if result.status != wanted {
                problems.push(format!(
                    "{name}: {} was {:?}, wanted {wanted:?} ({:?})",
                    result.name, result.status, result.detail
                ));
            }
            if result.status != Unscored && result.tests_run != Some(3) {
                problems.push(format!(
                    "{name}: {} ran {:?} tests",
                    result.name, result.tests_run
                ));
            }
        }
    }
    backend.shutdown().await.unwrap();
    let (containers, networks) = leftovers(&id).await;
    assert!(problems.is_empty(), "wrong verdicts: {problems:#?}");
    assert!(
        containers.is_empty() && networks.is_empty(),
        "left behind: {containers:?} {networks:?}"
    );
}

// Catches a missing image being downloaded or a stale pin being accepted.
#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn a_missing_image_is_refused_without_any_download() {
    let id = run_id("missing");
    let backend = build_backend(BackendKind::Docker, &id, 0);
    backend.check_available().await.unwrap();
    let missing = format!("sha256:{}", "f".repeat(64));
    let error = backend
        .evaluate(&request(1, "CTXY-CANARY", &missing))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("no download attempted"),
        "{error}"
    );
    backend.shutdown().await.unwrap();
    let (containers, networks) = leftovers(&id).await;
    assert!(containers.is_empty() && networks.is_empty());
}

// Catches cancellation during a running check leaving containers or networks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon and the pinned Python image"]
async fn cancelling_a_running_check_removes_everything_it_created() {
    let canary = Canary::start();
    let id = run_id("cancel");
    let backend: Arc<dyn Backend> = Arc::from(build_backend(BackendKind::Docker, &id, 0));
    backend.check_available().await.unwrap();
    let running = Arc::clone(&backend);
    let task = tokio::spawn(async move {
        running
            .evaluate(&request(canary.port, "CTXY-CANARY", IMAGE_DIGEST))
            .await
    });
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (during, _) = leftovers(&id).await;
    assert!(
        !during.is_empty(),
        "the check was not running when cancelled; the test proves nothing"
    );
    task.abort();
    let _ = task.await;
    backend.shutdown().await.unwrap();
    let (containers, networks) = leftovers(&id).await;
    assert!(
        containers.is_empty(),
        "containers left behind: {containers:?}"
    );
    assert!(networks.is_empty(), "networks left behind: {networks:?}");
}
