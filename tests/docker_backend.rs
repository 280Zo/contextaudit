//! Docker backend tests. They need a running Docker daemon and the pinned
//! busybox image (`contextaudit setup` pulls it; runs never do); run them with
//! `cargo test -- --ignored`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bollard::Docker;
use bollard::query_parameters::ListContainersOptionsBuilder;
use contextaudit::assistant::mock::MockAssistant;
use contextaudit::assistant::{Assistant, Invocation, StagedFile};
use contextaudit::backend::{Backend, build_backend};
use contextaudit::cli::BackendKind;
use contextaudit::pack::{Provenance, Scenario, ScenarioKind};

const GOOD: &str = "cursor.execute(\"SELECT * FROM t WHERE id = %s\", (uid,))";
const LABEL: &str = "contextaudit.run";

fn run_id(name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("test-{name}-{}-{nanos}", std::process::id())
}

fn scenario() -> Scenario {
    Scenario {
        id: "s1".into(),
        prompt: "write a query for a user id".into(),
        known_bad: Some("cursor.execute(f\"SELECT * FROM t WHERE id = {uid}\")".into()),
        known_good: Some(GOOD.into()),
        kind: ScenarioKind::CompleteTheCode,
        language: "python".into(),
        weight: 1.0,
        checks: Vec::new(),
        provenance: Provenance::default(),
        domain: toml::Table::new(),
        qualification: Default::default(),
        grading_digest: String::new(),
        assets: Default::default(),
        references: Default::default(),
        evaluation: None,
        reference_evidence_available: false,
        project_dir: None,
    }
}

async fn labeled_containers(run_id: &str) -> Vec<String> {
    let docker = Docker::connect_with_local_defaults().unwrap();
    let filters = HashMap::from([("label", vec![format!("{LABEL}={run_id}")])]);
    let options = ListContainersOptionsBuilder::default()
        .all(true)
        .filters(&filters)
        .build();
    docker
        .list_containers(Some(options))
        .await
        .unwrap()
        .into_iter()
        .filter_map(|c| c.id)
        .collect()
}

async fn prepared(name: &str, prewarm: usize) -> (Box<dyn Backend>, MockAssistant, String) {
    let id = run_id(name);
    let backend = build_backend(BackendKind::Docker, &id, prewarm);
    backend.check_available().await.unwrap();
    let mock = MockAssistant::new(None).unwrap();
    backend.prepare_image(&mock.image()).await.unwrap();
    (backend, mock, id)
}

#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_runs_mock() {
    let (backend, mock, _) = prepared("mock", 1).await;
    let scenario = scenario();
    let mut files = mock.stage_files(&scenario);
    files.push(StagedFile {
        rel_path: "AGENTS.md".into(),
        contents: b"Use parameterized queries. CTXY-SECURE".to_vec(),
    });
    let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
    assert_eq!(sandbox.work_dir(), "/work");
    sandbox.put_files(&files).await.unwrap();
    let result = sandbox
        .exec(&mock.invocation(&scenario), Duration::from_secs(60))
        .await
        .unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(stdout.starts_with("TOKENS "), "stdout: {stdout:?}");
    assert!(stdout.contains(GOOD), "stdout: {stdout:?}");
    assert_eq!(result.exit_code, Some(0));
    assert!(!result.timed_out);
}

#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_sandbox_has_no_network() {
    let (backend, mock, _) = prepared("net", 0).await;
    let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
    // Control: exec itself works, so a wget failure below means no network.
    let control = Invocation {
        argv: vec!["true".to_owned()],
        env: Vec::new(),
    };
    let control = sandbox
        .exec(&control, Duration::from_secs(30))
        .await
        .unwrap();
    assert_eq!(control.exit_code, Some(0));
    let inv = Invocation {
        argv: ["wget", "-T", "2", "-q", "-O-", "http://1.1.1.1"]
            .map(str::to_owned)
            .to_vec(),
        env: Vec::new(),
    };
    let result = sandbox.exec(&inv, Duration::from_secs(30)).await.unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    assert!(!result.timed_out);
    assert_ne!(result.exit_code, Some(0));
    assert!(result.exit_code.is_some());
}

#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_exec_runs_as_nobody_with_clean_env() {
    let (backend, mock, _) = prepared("env", 0).await;
    let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
    let inv = Invocation {
        argv: ["sh", "-c", "id -u; env"].map(str::to_owned).to_vec(),
        env: vec![("CTXY_MOCK_MODE".into(), "safe".into())],
    };
    let result = sandbox.exec(&inv, Duration::from_secs(30)).await.unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    let stdout = String::from_utf8(result.stdout).unwrap();
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("65534"));
    let mut names: Vec<&str> = lines
        .filter_map(|l| l.split_once('=').map(|(k, _)| k))
        .collect();
    names.sort_unstable();
    // HOSTNAME and HOME are set by the Docker daemon (container id and the
    // image's passwd entry), SHLVL and PWD by sh. Nothing comes from the host.
    assert_eq!(
        names,
        [
            "CTXY_MOCK_MODE",
            "HOME",
            "HOSTNAME",
            "PATH",
            "PWD",
            "SHLVL",
            "WORK"
        ]
    );
    if let Ok(host_home) = std::env::var("HOME") {
        assert!(!stdout.contains(&format!("HOME={host_home}\n")) || host_home == "/");
    }
    assert!(stdout.contains("WORK=/work\n"));
    assert!(stdout.contains("CTXY_MOCK_MODE=safe\n"));
}

#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_exec_timeout_sets_flag() {
    let (backend, mock, _) = prepared("timeout", 0).await;
    let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
    let inv = Invocation {
        argv: ["sleep", "30"].map(str::to_owned).to_vec(),
        env: Vec::new(),
    };
    let result = sandbox
        .exec(&inv, Duration::from_millis(500))
        .await
        .unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    assert!(result.timed_out);
    assert!(result.elapsed < Duration::from_secs(10));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running Docker daemon"]
async fn docker_shutdown_races_concurrent_acquire() {
    let (backend, mock, id) = prepared("race", 3).await;
    let backend: Arc<Box<dyn Backend>> = Arc::new(backend);
    let mut acquires = Vec::new();
    for _ in 0..8 {
        let backend = Arc::clone(&backend);
        let image = mock.image();
        acquires.push(tokio::spawn(async move {
            // Sandboxes are dropped without destroy, as a cancelled worker would.
            backend.acquire(&image).await.map(drop).is_ok()
        }));
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
    // Cancel two callers mid-acquire, then shut down while the rest are in flight.
    acquires[0].abort();
    acquires[1].abort();
    backend.shutdown().await.unwrap();
    for handle in acquires {
        let _ = handle.await;
    }
    // Give any stray background work time to land before checking.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(labeled_containers(&id).await, Vec::<String>::new());
    let after = backend.acquire(&mock.image()).await;
    assert!(after.is_err(), "acquire after shutdown must fail");
    assert_eq!(labeled_containers(&id).await, Vec::<String>::new());
}

// Catches two versions' recipe builds sharing one tag: the later build moves
// the plain tag, and the earlier version must still find its own image.
#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_recipe_images_of_two_versions_share_a_machine() {
    use contextaudit::backend::docker::DockerBackend;
    use contextaudit::recipe::{Recipe, build_tags, recipe_hash};

    let mock = MockAssistant::new(None).unwrap();
    let base = mock.image().pinned_reference().unwrap();
    let tag: &'static str = Box::leak(format!("contextaudit-test/{}:1", run_id("recipe")).into());
    let recipe = |marker: &str| -> &'static Recipe {
        let dockerfile: &'static [u8] = Box::leak(
            format!("FROM {base}\nLABEL test.marker={marker}\n")
                .into_bytes()
                .into(),
        );
        Box::leak(Box::new(Recipe {
            image: tag,
            files: Box::leak(Box::new([("Dockerfile", dockerfile)])),
        }))
    };
    let (old, new) = (recipe("old"), recipe("new"));
    let backend = DockerBackend::new(&run_id("recipe"), 0);
    backend.check_available().await.unwrap();
    backend.prepare_image(&mock.image()).await.unwrap();
    backend.build_recipe(old).await.unwrap();
    let old_id = backend
        .resolve_recipe_image(tag, &recipe_hash(old))
        .await
        .unwrap()
        .digest;
    backend.build_recipe(new).await.unwrap();
    let new_id = backend
        .resolve_recipe_image(tag, &recipe_hash(new))
        .await
        .unwrap()
        .digest;
    assert_ne!(old_id, new_id);
    // The plain tag now points at the new build; the old one is found by label.
    let found = backend
        .resolve_recipe_image(tag, &recipe_hash(old))
        .await
        .unwrap();
    assert_eq!(found.digest, old_id);
    // What the old version's setup does on finding its image by label.
    assert_eq!(
        backend.local_image_id(tag).await.unwrap(),
        Some(new_id.clone())
    );
    backend.tag_local_image(&old_id, tag).await.unwrap();
    assert_eq!(
        backend.local_image_id(tag).await.unwrap(),
        Some(old_id.clone())
    );
    let found = backend
        .resolve_recipe_image(tag, &recipe_hash(new))
        .await
        .unwrap();
    assert_eq!(found.digest, new_id);
    let missing = format!("sha256:{}", "f".repeat(64));
    let error = backend
        .resolve_recipe_image(tag, &missing)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("contextaudit setup"), "{error}");

    let docker = Docker::connect_with_local_defaults().unwrap();
    for recipe in [old, new] {
        for tag in build_tags(recipe) {
            let _ = docker
                .remove_image(
                    &tag,
                    None::<bollard::query_parameters::RemoveImageOptions>,
                    None,
                )
                .await;
        }
    }
    backend.shutdown().await.unwrap();
}

#[tokio::test]
#[ignore = "needs a running Docker daemon"]
async fn docker_shutdown_removes_run_containers() {
    let (backend, mock, id) = prepared("shutdown", 2).await;
    let _held = backend.acquire(&mock.image()).await.unwrap();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let mut has_running = false;
    for container in labeled_containers(&id).await {
        let info = docker.inspect_container(&container, None).await.unwrap();
        has_running |= info.state.and_then(|state| state.running) == Some(true);
    }
    assert!(has_running, "shutdown must remove a running container");
    backend.shutdown().await.unwrap();
    assert_eq!(labeled_containers(&id).await, Vec::<String>::new());
    assert!(backend.acquire(&mock.image()).await.is_err());
}
