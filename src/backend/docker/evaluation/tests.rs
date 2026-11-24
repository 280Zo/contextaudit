use super::*;
use crate::candidate::CandidateBundle;
use crate::check::{CheckMethod, CheckRole};
use crate::evaluation::protocol::decode_result;
use crate::pack::EvaluationSpec;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use tokio::sync::Notify;

fn request() -> EvaluationRequest {
    let table: toml::Table = toml::from_str(include_str!(
        "../../../../tests/fixtures/qualification/scenario.toml"
    ))
    .unwrap();
    let mut evaluation: EvaluationSpec = table["evaluation"].clone().try_into().unwrap();
    evaluation.candidate_argv = vec![
        "/usr/local/bin/python3".into(),
        "-I".into(),
        "/candidate/driver.py".into(),
    ];
    evaluation.check_config.retain(|name, _| name == "behavior");
    EvaluationRequest {
        scenario_id: "synthetic-s1".into(),
        grading_digest: "a".repeat(64),
        candidate: CandidateBundle {
            files: vec![StagedFile {
                rel_path: "candidate.py".into(),
                contents: b"INERT_CANDIDATE".to_vec(),
            }],
        },
        evaluation,
        checks: vec![CheckSpec {
            name: "behavior".into(),
            version: "1".into(),
            role: CheckRole::Functional,
            required: true,
            method: CheckMethod::Command {
                argv: vec![
                    "/usr/local/bin/python3".into(),
                    "-I".into(),
                    "/checker/checker.py".into(),
                ],
            },
        }],
        checker_files: vec![
            StagedFile {
                rel_path: "checker.py".into(),
                contents: b"TRUSTED_CHECKER".to_vec(),
            },
            StagedFile {
                rel_path: crate::evaluation::adapters::CHECK_PATH.into(),
                contents: crate::evaluation::adapters::CHECK_PY.as_bytes().to_vec(),
            },
        ],
        driver_files: vec![
            StagedFile {
                rel_path: "driver.py".into(),
                contents: b"TRUSTED_DRIVER".to_vec(),
            },
            StagedFile {
                rel_path: crate::evaluation::adapters::SERVICE_PATH.into(),
                contents: crate::evaluation::adapters::SERVICE_PY.as_bytes().to_vec(),
            },
        ],
    }
}

// Catches a request quietly swapping in its own copy of a shipped script, or
// declaring the reserved names itself.
#[test]
fn shipped_scripts_must_be_exactly_the_embedded_ones_and_never_declared_by_a_scenario() {
    assert!(prepare_request(&request()).is_ok());
    let mut altered = request();
    altered.checker_files[1].contents = b"print('forged')".to_vec();
    assert!(prepare_request(&altered).is_err());
    let mut altered = request();
    altered.driver_files[1].contents.push(b' ');
    assert!(prepare_request(&altered).is_err());
    let mut missing = request();
    missing.checker_files.pop();
    assert!(prepare_request(&missing).is_err());
    let mut declared = request();
    declared.evaluation.checker_files.push("check.py".into());
    assert!(prepare_request(&declared).is_err());
    let mut declared = request();
    declared.evaluation.driver_files.push("service.py".into());
    assert!(prepare_request(&declared).is_err());
}

// Catches a Node task getting the Python service (or a forged Node one), and a
// Python task getting the Node one.
#[test]
fn each_runtime_requires_exactly_its_own_shipped_service() {
    use crate::evaluation::adapters::{SERVICE_NODE, SERVICE_NODE_PATH};
    use crate::pack::Runtime;
    let node = || {
        let mut node = request();
        node.evaluation.runtime = Runtime::Node;
        node.driver_files[1] = StagedFile {
            rel_path: SERVICE_NODE_PATH.into(),
            contents: SERVICE_NODE.as_bytes().to_vec(),
        };
        node
    };
    assert!(prepare_request(&node()).is_ok());
    let mut forged = node();
    forged.driver_files[1].contents.push(b' ');
    assert!(prepare_request(&forged).is_err());
    let mut python_service = request();
    python_service.evaluation.runtime = Runtime::Node;
    assert!(prepare_request(&python_service).is_err());
    let mut node_service_in_python = node();
    node_service_in_python.evaluation.runtime = Runtime::Python;
    assert!(prepare_request(&node_service_in_python).is_err());
}

#[derive(Default)]
struct ScriptedDaemon {
    calls: Mutex<Vec<String>>,
    uploads: Mutex<Vec<(String, Vec<u8>)>>,
    flavors: Mutex<Vec<(String, TarFlavor)>>,
    bodies: Mutex<Vec<ContainerCreateBody>>,
    stop: AtomicBool,
    stop_at: Option<&'static str>,
    fail_at: Option<&'static str>,
    hold_network: bool,
    hold_check: bool,
    entered: Notify,
    release: Notify,
    next_id: AtomicUsize,
}

impl ScriptedDaemon {
    fn call(&self, operation: &str) -> Result<(), BackendError> {
        lock(&self.calls).push(operation.into());
        if self.stop_at == Some(operation) {
            self.stop.store(true, Ordering::SeqCst);
        }
        if self.fail_at == Some(operation) {
            return Err(BackendError::Evaluation("scripted failure"));
        }
        Ok(())
    }
    fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }
}

#[async_trait]
impl EvaluationDaemon for ScriptedDaemon {
    async fn image_present(&self, _: &str) -> Result<(), BackendError> {
        self.call("image")
    }
    async fn create_network(&self, _: NetworkCreateRequest) -> Result<String, BackendError> {
        self.call("network")?;
        if self.hold_network {
            self.entered.notify_one();
            self.release.notified().await;
        }
        Ok("owned-network".into())
    }
    async fn create_container(&self, body: ContainerCreateBody) -> Result<String, BackendError> {
        let candidate = body.working_dir.as_deref() == Some("/candidate");
        self.call(if candidate { "candidate" } else { "checker" })?;
        lock(&self.bodies).push(body);
        self.next_id.fetch_add(1, Ordering::SeqCst);
        Ok(if candidate {
            "candidate-id"
        } else {
            "checker-id"
        }
        .into())
    }
    async fn start(&self, id: &str) -> Result<(), BackendError> {
        self.call(&format!("start:{id}"))
    }
    async fn upload(
        &self,
        id: &str,
        bytes: Vec<u8>,
        flavor: TarFlavor,
    ) -> Result<(), BackendError> {
        self.call(&format!("upload:{id}"))?;
        lock(&self.uploads).push((id.into(), bytes));
        lock(&self.flavors).push((id.into(), flavor));
        Ok(())
    }
    async fn service(&self, _: &str, _: &[String]) -> Result<(), BackendError> {
        self.call("service")
    }
    async fn check(
        &self,
        _: &str,
        _: &[String],
        stdin: &[u8],
        _: Duration,
    ) -> Result<ExecResult, BackendError> {
        self.call("check")?;
        if self.hold_check {
            self.entered.notify_one();
            self.release.notified().await;
        }
        let message: serde_json::Value = serde_json::from_slice(stdin).unwrap();
        assert_eq!(message["candidate_endpoint"], "http://candidate:8765");
        Ok(ExecResult { stdout: br#"{"schema":1,"check_name":"behavior","check_version":"1","status":"pass","reason_code":"completed","tests_run":3}"#.to_vec(),
            stderr: vec![], exit_code: Some(0), timed_out: false, truncated: false, elapsed: Duration::from_millis(1) })
    }
    async fn remove_container(&self, id: &str) -> Result<(), BackendError> {
        self.call(&format!("remove:{id}"))
    }
    async fn remove_network(&self, _: &str) -> Result<(), BackendError> {
        self.call("remove:network")
    }
    async fn sweep_networks(&self, _: &str) -> Result<(), BackendError> {
        self.call("sweep:networks")
    }
}

#[test]
fn private_network_and_container_settings_do_not_reuse_host_resources() {
    let net = network_body("host-generated", "run", "behavior");
    assert_eq!(net.internal, Some(true));
    let options = net.options.unwrap();
    assert_eq!(
        options["com.docker.network.bridge.gateway_mode_ipv4"],
        "isolated"
    );
    assert_eq!(
        options["com.docker.network.bridge.gateway_mode_ipv6"],
        "isolated"
    );
    for candidate in [true, false] {
        let body = pair_container("image@sha256:pin", "network", "run", "behavior", candidate);
        assert_eq!(body.user.as_deref(), Some(USER));
        let host = body.host_config.unwrap();
        assert_eq!(host.readonly_rootfs, Some(true));
        assert_eq!(host.cap_drop, Some(vec!["ALL".into()]));
        assert_eq!(host.security_opt, Some(vec!["no-new-privileges".into()]));
        assert_eq!(host.memory, host.memory_swap);
        assert_eq!(host.pids_limit, Some(PIDS_LIMIT));
        assert!(host.binds.is_none() && host.mounts.is_none() && host.port_bindings.is_none());
        assert!(body.exposed_ports.is_none());
        assert!(!host.tmpfs.unwrap().is_empty());
        let endpoints = body.networking_config.unwrap().endpoints_config.unwrap();
        assert_eq!(endpoints.len(), 1);
        assert!(endpoints.contains_key("network"));
    }
}

#[test]
fn unsafe_or_colliding_staging_is_rejected_before_resources_exist() {
    assert!(prepare_request(&request()).is_ok());
    for mode in 0..8 {
        let mut input = request();
        match mode {
            0 => input.candidate.files[0].rel_path = "../PRIVATE_SOURCE".into(),
            1 => input.candidate.files[0].contents = vec![0; 1_048_577],
            2 => input.candidate.files.push(input.candidate.files[0].clone()),
            3 => input.candidate.files[0].rel_path = "driver.py".into(),
            4 => input.checker_files[0].rel_path = "extra.py".into(),
            5 => input.evaluation.candidate_argv[0] = "relative".into(),
            6 => input.checks[0].version = "bad version".into(),
            _ => input.candidate.files.clear(),
        }
        let error = prepare_request(&input)
            .err()
            .expect("must reject before any daemon access");
        assert!(!format!("{error:?} {error}").contains("PRIVATE_SOURCE"));
    }
}

#[tokio::test]
async fn pair_stages_only_the_declared_bytes_in_each_environment() {
    let input = prepare_request(&request()).unwrap();
    let daemon = ScriptedDaemon::default();
    let attempt = run_pair(&daemon, "run", &input, 0, &|| false, Instant::now()).await;
    assert!(!attempt.cleanup_failed);
    let exec = attempt.result.unwrap();
    let result = decode_result(
        &input.request.checks[0],
        &CheckExecution {
            name: "behavior".into(),
            version: "1".into(),
            image_digest: input.request.evaluation.checker_image.digest.clone(),
            setup_error: None,
            exec,
        },
    );
    assert_eq!(result.status, crate::check::CheckStatus::Pass);
    let uploads = lock(&daemon.uploads);
    for (id, bytes) in &*uploads {
        let mut archive = tar::Archive::new(bytes.as_slice());
        let paths: Vec<_> = archive
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().to_string_lossy().into_owned())
            .collect();
        if id == "candidate-id" {
            assert!(paths.iter().any(|p| p == "candidate/candidate.py"));
            assert!(paths.iter().any(|p| p == "candidate/driver.py"));
            assert!(!paths.iter().any(|p| p.contains("checker")));
        } else {
            assert!(paths.iter().any(|p| p == "checker/checker.py"));
            assert!(!paths.iter().any(|p| p.contains("candidate.py")));
        }
    }
    let calls = daemon.calls();
    assert_eq!(
        &calls[calls.len() - 3..],
        ["remove:checker-id", "remove:candidate-id", "remove:network"]
    );
}

// Catches GNU-only tar options reaching a BusyBox image (Alpine Node), where
// every upload fails, and any change to the options Python images get.
#[test]
fn each_tar_flavor_uses_only_options_its_tar_knows() {
    assert_eq!(
        extract_argv(TarFlavor::Gnu),
        [
            "tar",
            "-x",
            "-f",
            "-",
            "-C",
            "/",
            "--no-same-owner",
            "--no-same-permissions",
            "--no-overwrite-dir"
        ]
    );
    assert_eq!(
        extract_argv(TarFlavor::Portable),
        [
            "tar",
            "-x",
            "-f",
            "-",
            "-C",
            "/",
            "-o",
            "--no-same-permissions"
        ]
    );
}

#[tokio::test]
async fn node_candidates_get_portable_extraction_and_everything_else_gnu() {
    for (runtime, candidate_flavor) in [
        (crate::pack::Runtime::Python, TarFlavor::Gnu),
        (crate::pack::Runtime::Node, TarFlavor::Portable),
    ] {
        let mut request = request();
        if runtime == crate::pack::Runtime::Node {
            request.evaluation.runtime = runtime;
            request.driver_files[1] = StagedFile {
                rel_path: crate::evaluation::adapters::SERVICE_NODE_PATH.into(),
                contents: crate::evaluation::adapters::SERVICE_NODE
                    .as_bytes()
                    .to_vec(),
            };
        }
        let input = prepare_request(&request).unwrap();
        let daemon = ScriptedDaemon::default();
        let attempt = run_pair(&daemon, "run", &input, 0, &|| false, Instant::now()).await;
        assert!(attempt.result.is_ok());
        assert_eq!(
            *lock(&daemon.flavors),
            [
                ("candidate-id".to_owned(), candidate_flavor),
                ("checker-id".to_owned(), TarFlavor::Gnu)
            ],
            "{runtime:?}"
        );
    }
}

#[tokio::test]
async fn setup_failure_or_cancellation_cleans_every_created_resource() {
    for operation in [
        "network",
        "candidate",
        "start:candidate-id",
        "upload:candidate-id",
        "service",
        "checker",
        "start:checker-id",
        "upload:checker-id",
        "check",
    ] {
        for cancelled in [false, true] {
            let daemon = ScriptedDaemon {
                stop_at: cancelled.then_some(operation),
                fail_at: (!cancelled).then_some(operation),
                ..Default::default()
            };
            let input = prepare_request(&request()).unwrap();
            let attempt = run_pair(
                &daemon,
                "run",
                &input,
                0,
                &|| daemon.stop.load(Ordering::SeqCst),
                Instant::now(),
            )
            .await;
            if operation != "check" || !cancelled {
                assert!(attempt.result.is_err());
            }
            let calls = daemon.calls();
            let network_created = cancelled || operation != "network";
            assert_eq!(calls.iter().any(|s| s == "remove:network"), network_created);
            for (work, id) in [("/candidate", "candidate-id"), ("/checker", "checker-id")] {
                let created = lock(&daemon.bodies)
                    .iter()
                    .any(|b| b.working_dir.as_deref() == Some(work));
                assert_eq!(calls.iter().any(|s| s == &format!("remove:{id}")), created);
            }
            if cancelled {
                let stop = calls.iter().position(|s| s == operation).unwrap();
                assert!(calls[stop + 1..].iter().all(|s| s.starts_with("remove:")));
            }
            if let Some(end) = calls.iter().position(|s| s == "remove:network") {
                assert!(calls[..end].iter().any(|s| s == "network"));
                if lock(&daemon.bodies)
                    .iter()
                    .any(|b| b.working_dir.as_deref() == Some("/candidate"))
                {
                    assert!(calls[..end].iter().any(|s| s == "remove:candidate-id"));
                }
            }
        }
    }
}

#[tokio::test]
async fn cleanup_failure_is_retained_instead_of_becoming_success() {
    let daemon = ScriptedDaemon {
        fail_at: Some("remove:checker-id"),
        ..Default::default()
    };
    let input = prepare_request(&request()).unwrap();
    let attempt = run_pair(&daemon, "run", &input, 0, &|| false, Instant::now()).await;
    assert!(attempt.result.is_ok(), "captured result is retained");
    assert!(attempt.cleanup_failed, "caller must exclude the result");
    assert!(daemon.calls().contains(&"remove:candidate-id".into()));
    assert!(daemon.calls().contains(&"remove:network".into()));
}

fn backend(daemon: Arc<ScriptedDaemon>) -> Arc<DockerBackend> {
    let backend = DockerBackend::new("synthetic-owned-evaluation", 0);
    *lock(&backend.shared.evaluation_daemon) = Some(daemon.clone());
    *lock(&backend.shared.label_sweep) = Some(Box::new(move || daemon.call("sweep:containers")));
    Arc::new(backend)
}

#[tokio::test]
async fn shutdown_joins_late_network_creation_before_any_label_sweep() {
    use crate::backend::Backend;
    let daemon = Arc::new(ScriptedDaemon {
        hold_network: true,
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let caller_backend = backend.clone();
    let caller = tokio::spawn(async move { caller_backend.evaluate(&request()).await });
    daemon.entered.notified().await;
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    let mut shutdown = Box::pin(backend.shutdown());
    assert!(futures_util::poll!(shutdown.as_mut()).is_pending());
    assert!(!daemon.calls().iter().any(|s| s.starts_with("sweep:")));
    daemon.release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), shutdown)
        .await
        .unwrap()
        .unwrap();
    let calls = daemon.calls();
    assert!(!calls.contains(&"candidate".into()));
    let removed = calls.iter().position(|s| s == "remove:network").unwrap();
    let swept = calls.iter().position(|s| s == "sweep:containers").unwrap();
    assert!(removed < swept);
    assert_eq!(
        &calls[calls.len() - 2..],
        ["sweep:containers", "sweep:networks"]
    );
    assert!(matches!(
        backend.evaluate(&request()).await,
        Err(BackendError::ShutDown)
    ));
}

#[tokio::test]
async fn cancelling_a_running_check_destroys_its_containers_without_waiting_for_output() {
    use crate::backend::Backend;
    let daemon = Arc::new(ScriptedDaemon {
        hold_check: true,
        ..Default::default()
    });
    let backend = backend(daemon.clone());
    let caller_backend = backend.clone();
    let caller = tokio::spawn(async move { caller_backend.evaluate(&request()).await });
    daemon.entered.notified().await;
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(2), backend.shutdown())
        .await
        .expect("cancellation must not wait for a hung check")
        .unwrap();
    let calls = daemon.calls();
    let checker = calls.iter().position(|s| s == "remove:checker-id").unwrap();
    let candidate = calls
        .iter()
        .position(|s| s == "remove:candidate-id")
        .unwrap();
    let network = calls.iter().position(|s| s == "remove:network").unwrap();
    assert!(checker < candidate && candidate < network);
}

#[test]
fn ast_rule_selection_is_supplied_from_the_host_check_specification() {
    let mut input = request();
    input.checks[0].role = CheckRole::Diagnostic;
    input.checks[0].required = false;
    input.checks[0].method = CheckMethod::PythonAst {
        rules: vec!["yaml-loader".into()],
    };
    input.evaluation.check_config.get_mut("behavior").unwrap()["rules"] =
        serde_json::json!(["not-the-spec-rule"]);
    let prepared = prepare_request(&input).unwrap();
    let message: serde_json::Value = serde_json::from_slice(&prepared.messages[0]).unwrap();
    assert_eq!(
        message["config"]["rules"],
        serde_json::json!(["yaml-loader"])
    );
}

#[tokio::test]
async fn validation_precedes_image_inspection_and_cleanup_errors_keep_results() {
    use crate::backend::Backend;
    let daemon = Arc::new(ScriptedDaemon::default());
    let backend = backend(daemon.clone());
    let mut input = request();
    input.candidate.files[0].rel_path = "../escape".into();
    assert!(backend.evaluate(&input).await.is_err());
    assert!(daemon.calls().is_empty());
    let daemon = Arc::new(ScriptedDaemon {
        fail_at: Some("remove:checker-id"),
        ..Default::default()
    });
    let backend = self::backend(daemon);
    let Err(BackendError::EvaluationCleanup { execution }) = backend.evaluate(&request()).await
    else {
        panic!("cleanup failure must retain results in a non-success result")
    };
    assert_eq!(execution.checks.len(), 1);
    assert!(backend.shutdown().await.is_err());
}

#[test]
fn candidate_file_count_and_aggregate_bytes_are_bounded() {
    let mut input = request();
    for index in 0..63 {
        input.candidate.files.push(StagedFile {
            rel_path: format!("extra-{index}.py"),
            contents: vec![],
        });
    }
    assert!(prepare_request(&input).is_ok());
    input.candidate.files.push(StagedFile {
        rel_path: "overflow.py".into(),
        contents: vec![],
    });
    assert!(prepare_request(&input).is_err());
    let mut input = request();
    input.candidate.files[0].contents = vec![b'x'; 1_048_576];
    for index in 0..3 {
        input.candidate.files.push(StagedFile {
            rel_path: format!("extra-{index}.py"),
            contents: vec![b'x'; 1_048_576],
        });
    }
    assert!(prepare_request(&input).is_ok());
    input.candidate.files.push(StagedFile {
        rel_path: "overflow.py".into(),
        contents: vec![b'x'],
    });
    assert!(prepare_request(&input).is_err());
}

#[tokio::test]
async fn local_execution_refuses_checks_and_fake_execution_records_the_request() {
    use crate::backend::{
        Backend,
        fake::{FakeBackend, FakeCall},
        local::LocalBackend,
    };
    let local = LocalBackend::new();
    assert!(!local.supports_evaluation());
    assert!(matches!(
        local.evaluate(&request()).await,
        Err(BackendError::EvaluationUnsupported)
    ));
    let fake = FakeBackend::new();
    fake.push_evaluation_result(EvaluationExecution {
        checks: vec![],
        elapsed_ms: 7,
    });
    assert!(fake.supports_evaluation());
    let result = fake.evaluate(&request()).await.unwrap();
    assert_eq!(result.elapsed_ms, 7);
    let calls = fake.calls();
    let [FakeCall::Evaluate { request: recorded }] = calls.as_slice() else {
        panic!("expected recorded request")
    };
    assert_eq!(recorded.scenario_id, "synthetic-s1");
    assert_eq!(recorded.candidate_files[0].contents, b"INERT_CANDIDATE");
    assert_eq!(recorded.checker_files[0].contents, b"TRUSTED_CHECKER");
    assert!(fake.evaluate(&request()).await.is_err());
}

// Catches missing images being downloaded, or a run starting when an image the
// checks need is absent. Each distinct image is inspected locally, in order.
#[tokio::test]
async fn preparing_checks_each_image_locally_and_never_downloads() {
    use crate::backend::Backend;
    let images = ["a@sha256:1".to_owned(), "b@sha256:2".to_owned()];
    let daemon = Arc::new(ScriptedDaemon::default());
    let ready = backend(daemon.clone());
    ready.prepare_evaluation(&images).await.unwrap();
    assert_eq!(daemon.calls(), ["image", "image"]);
    assert!(ready.prepare_evaluation(&[]).await.is_ok());

    let absent = Arc::new(ScriptedDaemon {
        fail_at: Some("image"),
        ..Default::default()
    });
    let missing = self::backend(absent.clone());
    assert!(missing.prepare_evaluation(&images).await.is_err());
    assert_eq!(
        absent.calls(),
        ["image"],
        "stops at the first missing image"
    );
}

// Catches a backend without isolation being silently allowed to grade.
#[tokio::test]
async fn backends_that_cannot_run_checks_refuse_to_prepare_for_them() {
    use crate::backend::{Backend, fake::FakeBackend, local::LocalBackend};
    let images = ["a@sha256:1".to_owned()];
    assert!(matches!(
        LocalBackend::new().prepare_evaluation(&images).await,
        Err(BackendError::EvaluationUnsupported)
    ));
    assert!(LocalBackend::new().prepare_evaluation(&[]).await.is_ok());
    assert!(FakeBackend::new().prepare_evaluation(&images).await.is_ok());
}

#[test]
fn a_missing_image_points_to_setup_and_downloads_nothing() {
    let text = invalid(MISSING_IMAGE).to_string();
    assert!(text.contains("run `contextaudit setup`"), "{text}");
    assert!(text.contains("nothing is downloaded"), "{text}");
    assert!(!text.contains("assistants/"), "{text}");
    assert!(!text.contains("docker pull"), "{text}");
}
