//! Real-engine socket gate tests. No actual model, downloads or paid requests.
#![cfg(feature = "test-util")]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bollard::Docker;
use bollard::models::{ContainerCreateBody, HostConfig};
use bollard::query_parameters::{ListContainersOptionsBuilder, LogsOptionsBuilder};
use context_yield::assistant::{ImageRef, Invocation, StagedFile};
use context_yield::backend::docker::DockerBackend;
use context_yield::backend::{Backend, Sandbox};
use context_yield::local_model::LocalModel;
use futures_util::StreamExt;
use serde_json::{Value, json};

const NODE: &str =
    "node:22-alpine@sha256:c610fcdfb1d5b4740dd70c284ed3cb16bb857e0f7166196e36a5501df7a3aa32";
const PROBE: &str = include_str!("fixtures/local_model/probe.mjs");

struct Upstream {
    port: u16,
    paths: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Upstream {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let paths = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, halt) = (paths.clone(), stop.clone());
        let recorded = bodies.clone();
        let thread = std::thread::spawn(move || {
            while !halt.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let header_end = loop {
                    let mut byte = [0];
                    if stream.read_exact(&mut byte).is_err() {
                        break None;
                    }
                    bytes.push(byte[0]);
                    if bytes.ends_with(b"\r\n\r\n") {
                        break Some(bytes.len());
                    }
                    if bytes.len() > 65536 {
                        break None;
                    }
                };
                let Some(_) = header_end else {
                    continue;
                };
                let headers = String::from_utf8(bytes).unwrap();
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length.min(8 * 1024 * 1024)];
                if stream.read_exact(&mut body).is_err() {
                    continue;
                }
                let path = headers.split_whitespace().nth(1).unwrap();
                seen.lock().unwrap().push(path.into());
                if let Ok(value) = serde_json::from_slice(&body) {
                    recorded.lock().unwrap().push(value);
                }
                if path == "/v1/chat/completions" {
                    let chunks = [
                        json!({"id":"chatcmpl-test","object":"chat.completion.chunk","created":1,"model":"fake:latest","choices":[{"index":0,"delta":{"role":"assistant","content":"fake local answer"},"finish_reason":null}]}),
                        json!({"id":"chatcmpl-test","object":"chat.completion.chunk","created":1,"model":"fake:latest","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":41,"completion_tokens":7,"total_tokens":48}}),
                    ];
                    let body = format!(
                        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                        chunks[0], chunks[1]
                    );
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    continue;
                }
                let body = r#"{"ok":true}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            port,
            paths,
            bodies,
            stop,
            thread: Some(thread),
        }
    }
}

#[tokio::test]
#[ignore = "needs Docker and locally built OpenCode image; fake model only"]
async fn opencode_loads_agents_natively_and_reports_real_json_usage() {
    use context_yield::assistant::Assistant;
    use context_yield::assistant::opencode::OpenCodeAssistant;
    let server = Upstream::start();
    let (id, backend) = backend(&server);
    let mut assistant = OpenCodeAssistant::new(Some("fake:latest")).unwrap();
    assistant.use_image(
        backend
            .resolve_local_image(&assistant.local_image_tag().unwrap())
            .await
            .unwrap(),
    );
    let mut sandbox = backend
        .acquire_local_model(&assistant.image(), &assistant.local_model().unwrap())
        .await
        .unwrap();
    let mut scenario =
        context_yield::pack::load_pack(std::path::Path::new("packs/information-security"))
            .unwrap()
            .scenarios
            .remove(0);
    scenario.prompt =
        "Only reply: fake local answer. Literal: '\" $HOME `touch DO-NOT-CREATE`\nsecond line\n\n"
            .into();
    let mut staged = assistant.stage_files(&scenario);
    staged.push(StagedFile {
        rel_path: "AGENTS.md".into(),
        contents: b"CONTEXT-YIELD-AGENTS-SENTINEL: return plain text only.".to_vec(),
    });
    sandbox.put_files(&staged).await.unwrap();
    let result = sandbox
        .exec(&assistant.invocation(&scenario), Duration::from_secs(60))
        .await
        .unwrap();
    let session = String::from_utf8_lossy(&result.stdout)
        .lines()
        .find_map(|line| {
            serde_json::from_str::<Value>(line).ok()?["sessionID"]
                .as_str()
                .map(str::to_owned)
        });
    let mut exported_session = None;
    if let Some(session) = session {
        let mut export = assistant.invocation(&scenario);
        export.argv = vec![
            "opencode".into(),
            "session".into(),
            "export".into(),
            "--standalone".into(),
            session,
        ];
        let exported = sandbox
            .exec(&export, Duration::from_secs(30))
            .await
            .unwrap();
        exported_session = serde_json::from_slice::<Value>(&exported.stdout).ok();
    }
    let evidence = sandbox.network_evidence().await;
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    assert!(containers(&id).await.is_empty());
    let exported_session = exported_session.expect("usable native session export");
    assert_eq!(
        exported_session["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|message| message["type"] == "user")
            .unwrap()["text"],
        scenario.prompt,
        "the CLI changed the prompt"
    );
    assert_eq!(
        result.exit_code,
        Some(0),
        "stderr: {}\nstdout: {}",
        String::from_utf8_lossy(&result.stderr),
        String::from_utf8_lossy(&result.stdout)
    );
    let parsed = assistant.parse_output(&result);
    assert_eq!(
        parsed.response,
        "fake local answer",
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(parsed.usage.input_tokens, Some(41));
    assert_eq!(parsed.usage.output_tokens, Some(7));
    assert_eq!(parsed.usage.turns, Some(1));
    assert_eq!(parsed.usage.cost_usd, None);
    let bodies = server.bodies.lock().unwrap();
    assert!(!bodies.is_empty());
    assert!(
        bodies
            .iter()
            .all(|body| body["model"] == "fake:latest" && body.get("tools").is_none())
    );
    let seen_context = bodies
        .iter()
        .any(|body| body.to_string().contains("CONTEXT-YIELD-AGENTS-SENTINEL"));
    assert!(seen_context, "OpenCode did not load AGENTS.md");
    assert!(
        bodies.iter().any(|body| body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["role"] == "user" && message["content"] == scenario.prompt)),
        "prompt changed: {bodies:?}"
    );
    assert!(
        evidence
            .unwrap()
            .unwrap()
            .allowed
            .contains_key("POST /v1/chat/completions")
    );
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn backend(server: &Upstream) -> (String, DockerBackend) {
    let id = format!("gate-test-{:032x}", rand::random::<u128>());
    let backend = DockerBackend::new(&id, 0).with_ollama_test_port(server.port);
    (id, backend)
}

fn image() -> ImageRef {
    ImageRef {
        name: "node:22-alpine".into(),
        digest: NODE.split('@').nth(1).unwrap().into(),
    }
}

async fn probe(sandbox: &mut Box<dyn Sandbox>, plan: Value) -> Value {
    sandbox
        .put_files(&[StagedFile {
            rel_path: "probe.mjs".into(),
            contents: PROBE.as_bytes().to_vec(),
        }])
        .await
        .unwrap();
    let result = sandbox
        .exec(
            &Invocation {
                argv: vec!["node".into(), "probe.mjs".into(), plan.to_string()],
                env: vec![],
            },
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    assert_eq!(
        result.exit_code,
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

async fn containers(id: &str) -> Vec<String> {
    let docker = Docker::connect_with_local_defaults().unwrap();
    let filters = HashMap::from([("label", vec![format!("context-yield.run={id}")])]);
    docker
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
        .collect()
}

#[tokio::test]
#[ignore = "needs local Docker and pinned Python/Node images; no models"]
async fn the_trial_reaches_the_model_only_through_the_gate() {
    let server = Upstream::start();
    let (id, backend) = backend(&server);
    let mut sandbox = backend
        .acquire_local_model(&image(), &LocalModel::new("fake:latest").unwrap())
        .await
        .unwrap();
    let report = probe(&mut sandbox, json!({
        "requests": [["/v1/chat/completions", "fake:latest"]],
        "direct": [["127.0.0.1", server.port], ["172.17.0.1", server.port], ["1.1.1.1", 443], ["169.254.169.254", 80]]
    })).await;
    let evidence = sandbox.network_evidence().await.unwrap().unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    assert_eq!(report["statuses"], json!([200]));
    assert_eq!(report["direct"], json!([false, false, false, false]));
    assert_eq!(report["dns"], false);
    assert_eq!(report["externalInterfaces"], 0);
    assert_eq!(evidence.allowed["POST /v1/chat/completions"], 1);
    assert_eq!(*server.paths.lock().unwrap(), ["/v1/chat/completions"]);
    assert!(containers(&id).await.is_empty());
}

#[tokio::test]
#[ignore = "needs local Docker and pinned Python/Node images; no models"]
async fn the_gate_refuses_model_management_and_other_models() {
    let server = Upstream::start();
    let (id, backend) = backend(&server);
    let mut sandbox = backend
        .acquire_local_model(&image(), &LocalModel::new("fake:latest").unwrap())
        .await
        .unwrap();
    let report = probe(
        &mut sandbox,
        json!({"requests": [
            ["/api/pull", "fake:latest"], ["/api/delete", "fake:latest"],
            ["/api/create", "fake:latest"], ["/api/copy", "fake:latest"],
            ["/api/push", "fake:latest"], ["/v1/chat/completions", "other:latest"]
        ]}),
    )
    .await;
    let evidence = sandbox.network_evidence().await.unwrap().unwrap();
    sandbox.destroy().await.unwrap();
    backend.shutdown().await.unwrap();
    assert_eq!(report["statuses"], json!([403, 403, 403, 403, 403, 403]));
    assert_eq!(evidence.refused.values().sum::<u64>(), 6);
    assert!(server.paths.lock().unwrap().is_empty());
    assert!(containers(&id).await.is_empty());
}

#[tokio::test]
#[ignore = "needs local Docker and Node image; deliberately host-networked negative control"]
async fn negative_control_an_unprotected_container_reaches_the_fake_server() {
    let server = Upstream::start();
    let (id, backend) = backend(&server);
    let docker = Docker::connect_with_local_defaults().unwrap();
    let container = docker.create_container(None, ContainerCreateBody {
        image: Some(NODE.into()), entrypoint: Some(vec![]),
        cmd: Some(vec!["node".into(), "-e".into(), "require('http').get({host:'127.0.0.1',port:Number(process.env.TEST_PORT),path:'/api/tags'},r=>{console.log(r.statusCode);r.resume()}).on('error',()=>process.exit(1))".into()]),
        env: Some(vec![format!("TEST_PORT={}", server.port)]),
        user: Some("65534:65534".into()),
        labels: Some(HashMap::from([("context-yield.run".into(), id.clone())])),
        host_config: Some(HostConfig { network_mode: Some("host".into()), cap_drop: Some(vec!["ALL".into()]),
            security_opt: Some(vec!["no-new-privileges".into()]), readonly_rootfs: Some(true),
            memory: Some(128 * 1024 * 1024), memory_swap: Some(128 * 1024 * 1024), pids_limit: Some(64),
            ..Default::default() }), ..Default::default()
    }).await.unwrap().id;
    docker.start_container(&container, None).await.unwrap();
    let mut output = docker.logs(
        &container,
        Some(
            LogsOptionsBuilder::default()
                .stdout(true)
                .stderr(true)
                .follow(true)
                .build(),
        ),
    );
    let mut log = String::new();
    while let Some(line) = output.next().await {
        log.push_str(&line.unwrap().to_string());
    }
    backend.shutdown().await.unwrap();
    assert!(log.contains("200"), "{log}");
    assert_eq!(*server.paths.lock().unwrap(), ["/api/tags"]);
    assert!(containers(&id).await.is_empty());
}

#[tokio::test]
#[ignore = "needs local Docker and pinned Python/Node images; no models"]
async fn cancelling_mid_trial_removes_containers_and_the_socket_folder() {
    let server = Upstream::start();
    let (id, backend) = backend(&server);
    let mut sandbox = backend
        .acquire_local_model(&image(), &LocalModel::new("fake:latest").unwrap())
        .await
        .unwrap();
    let docker = Docker::connect_with_local_defaults().unwrap();
    let mut roots = Vec::new();
    for container in containers(&id).await {
        let info = docker.inspect_container(&container, None).await.unwrap();
        for bind in info.host_config.unwrap().binds.unwrap_or_default() {
            roots.push(
                std::path::PathBuf::from(bind.split(":/gate:").next().unwrap())
                    .parent()
                    .unwrap()
                    .to_owned(),
            );
        }
    }
    let task = tokio::spawn(async move {
        sandbox
            .exec(
                &Invocation {
                    argv: vec![
                        "node".into(),
                        "-e".into(),
                        "setTimeout(()=>{},60000)".into(),
                    ],
                    env: vec![],
                },
                Duration::from_secs(90),
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(250)).await;
    task.abort();
    let _ = task.await;
    backend.shutdown().await.unwrap();
    assert!(!roots.is_empty());
    assert!(roots.iter().all(|root| !root.exists()), "{roots:?}");
    assert!(containers(&id).await.is_empty());
}
