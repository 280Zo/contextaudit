//! Local Ollama model policy, preflight and model-gate evidence.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::network::{NetworkError, NetworkEvidence};

pub const GATE_SCRIPT: &str = include_str!("../network/gate/gate.py");
pub const FORWARD_SCRIPT: &str = include_str!("../network/gate/forward.mjs");
const MAX_REPLY: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModel {
    pub model: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalModelError {
    #[error("invalid model: use 1-128 ASCII letters, digits or ._/:-")]
    InvalidModel,
    #[error("Ollama is not answering: {0}")]
    OllamaUnreachable(String),
    #[error("Ollama returned an invalid or oversized model list")]
    BadReply,
}

impl LocalModel {
    pub fn new(model: &str) -> Result<Self, LocalModelError> {
        if !(1..=128).contains(&model.len())
            || !model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._/:-".contains(&c))
        {
            return Err(LocalModelError::InvalidModel);
        }
        Ok(Self {
            model: model.to_owned(),
        })
    }
}

pub fn parse_gate_summary(log: &str) -> Result<NetworkEvidence, NetworkError> {
    let json = log
        .lines()
        .rev()
        .find_map(|line| line.strip_prefix("CTXY-GATE-SUMMARY "))
        .ok_or(NetworkError::Summary("no summary line"))?;
    let evidence: NetworkEvidence = serde_json::from_str(json)
        .map_err(|_| NetworkError::Summary("the summary line is not valid"))?;
    for map in [&evidence.allowed, &evidence.refused] {
        if map.len() > 101
            || map
                .keys()
                .any(|key| key.len() > 253 || key.chars().any(char::is_control))
        {
            return Err(NetworkError::Summary("the summary is too large or invalid"));
        }
    }
    Ok(evidence)
}

/// A bounded, credential-free loopback-only request. Never pulls a model.
pub fn installed_models(
    addr: SocketAddr,
    timeout: Duration,
) -> Result<Vec<String>, LocalModelError> {
    let body = get(addr, "/api/tags", timeout)?;
    #[derive(serde::Deserialize)]
    struct ModelList {
        models: Vec<ModelName>,
    }
    #[derive(serde::Deserialize)]
    struct ModelName {
        name: String,
    }
    let list: ModelList = serde_json::from_slice(&body).map_err(|_| LocalModelError::BadReply)?;
    list.models
        .into_iter()
        .map(|entry| {
            LocalModel::new(&entry.name)
                .map(|m| m.model)
                .map_err(|_| LocalModelError::BadReply)
        })
        .collect()
}

/// The context window the server is actually using for `model`, read from its
/// list of loaded models; `None` when the model is not loaded or reports none.
pub fn loaded_context_length(
    addr: SocketAddr,
    model: &LocalModel,
    timeout: Duration,
) -> Result<Option<u64>, LocalModelError> {
    let body = get(addr, "/api/ps", timeout)?;
    #[derive(serde::Deserialize)]
    struct Loaded {
        models: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        name: String,
        context_length: Option<u64>,
    }
    let loaded: Loaded = serde_json::from_slice(&body).map_err(|_| LocalModelError::BadReply)?;
    let wanted = tagged(&model.model);
    Ok(loaded
        .models
        .into_iter()
        .find(|entry| tagged(&entry.name) == wanted)
        .and_then(|entry| entry.context_length))
}

/// A model name with an omitted tag spelled out as `:latest`.
pub fn tagged(name: &str) -> String {
    if name
        .rsplit('/')
        .next()
        .is_some_and(|part| part.contains(':'))
    {
        name.to_owned()
    } else {
        format!("{name}:latest")
    }
}

fn get(addr: SocketAddr, path: &str, timeout: Duration) -> Result<Vec<u8>, LocalModelError> {
    if !addr.ip().is_loopback() {
        return Err(LocalModelError::OllamaUnreachable(
            "loopback address required".into(),
        ));
    }
    let start = Instant::now();
    let unreachable = |error: std::io::Error| LocalModelError::OllamaUnreachable(error.to_string());
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(unreachable)?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(unreachable)?;
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .map_err(unreachable)?;
    let mut reply = Vec::new();
    loop {
        let remaining = timeout
            .checked_sub(start.elapsed())
            .filter(|t| !t.is_zero())
            .ok_or_else(|| LocalModelError::OllamaUnreachable("request timed out".into()))?;
        stream
            .set_read_timeout(Some(remaining))
            .map_err(unreachable)?;
        let mut chunk = [0; 8192];
        let size = stream.read(&mut chunk).map_err(unreachable)?;
        if size == 0 {
            break;
        }
        if reply.len() + size > MAX_REPLY {
            return Err(LocalModelError::BadReply);
        }
        reply.extend_from_slice(&chunk[..size]);
    }
    http_body(&reply).ok_or(LocalModelError::BadReply)
}

pub(crate) fn http_body(reply: &[u8]) -> Option<Vec<u8>> {
    let boundary = reply.windows(4).position(|w| w == b"\r\n\r\n")?;
    if boundary > 64 * 1024 {
        return None;
    }
    let header = std::str::from_utf8(&reply[..boundary]).ok()?;
    let mut lines = header.split("\r\n");
    let status = lines.next()?;
    if !status.starts_with("HTTP/1.1 200 ") && !status.starts_with("HTTP/1.0 200 ") {
        return None;
    }
    let mut length = None;
    let mut chunked = false;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return None;
            }
            length = Some(value.trim().parse::<usize>().ok()?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        }
    }
    let mut body = &reply[boundary + 4..];
    if chunked {
        if length.is_some() {
            return None;
        }
        let mut decoded = Vec::new();
        loop {
            let end = body.windows(2).position(|w| w == b"\r\n")?;
            let size = http_chunk_size(&body[..end])?;
            body = &body[end + 2..];
            if size == 0 {
                loop {
                    let end = body.windows(2).position(|w| w == b"\r\n")?;
                    if end == 0 {
                        return (body.len() == 2).then_some(decoded);
                    }
                    if !body[..end].contains(&b':') {
                        return None;
                    }
                    body = &body[end + 2..];
                }
            }
            let chunk = body.get(..size)?;
            if body.get(size..size.checked_add(2)?)? != b"\r\n" {
                return None;
            }
            decoded.extend_from_slice(chunk);
            body = &body[size + 2..];
        }
    }
    if length.is_some_and(|size| size != body.len()) {
        return None;
    }
    Some(body.to_vec())
}

pub(crate) fn http_chunk_size(line: &[u8]) -> Option<usize> {
    let size = line.split(|&b| b == b';').next()?;
    if size.is_empty() || !size.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    usize::from_str_radix(std::str::from_utf8(size).ok()?, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    #[test]
    fn model_validation_matches_cli_limits() {
        for name in ["llama3.1:8b", "qwen-security", "org/model:v1", "a_b-c.d"] {
            assert_eq!(LocalModel::new(name).unwrap().model, name);
        }
        for name in ["", "a b", "$(cmd)", "a\nb", "é", &"a".repeat(129)] {
            assert!(matches!(
                LocalModel::new(name),
                Err(LocalModelError::InvalidModel)
            ));
        }
        assert!(LocalModel::new(&"a".repeat(128)).is_ok());
    }

    #[test]
    fn summary_reads_last_marker_and_rejects_bad_evidence() {
        let log = "noise\nCTXY-GATE-SUMMARY {\"allowed\":{},\"refused\":{}}\n\
            CTXY-GATE-SUMMARY {\"allowed\":{\"POST /v1/chat/completions\":2},\"refused\":{\"POST /api/pull\":1}}\n";
        let evidence = parse_gate_summary(log).unwrap();
        assert_eq!(evidence.allowed["POST /v1/chat/completions"], 2);
        assert_eq!(evidence.refused["POST /api/pull"], 1);
        for bad in [
            "",
            "CTXY-GATE-SUMMARY nope",
            "CTXY-RELAY-SUMMARY {}",
            "CTXY-GATE-SUMMARY {\"allowed\":{}}",
            "CTXY-GATE-SUMMARY {\"allowed\":{},\"refused\":{},\"extra\":1}",
        ] {
            assert!(parse_gate_summary(bad).is_err());
        }
        let mut evidence = evidence;
        evidence.allowed.insert("x".repeat(254), 1);
        assert!(
            parse_gate_summary(&format!(
                "CTXY-GATE-SUMMARY {}",
                serde_json::to_string(&evidence).unwrap()
            ))
            .is_err()
        );
    }

    fn serve(reply: Vec<u8>) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
        serve_path("/api/tags", reply)
    }

    fn serve_path(
        path: &'static str,
        reply: Vec<u8>,
    ) -> (std::net::SocketAddr, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0; 1024];
            let n = stream.read(&mut request).unwrap();
            assert!(request[..n].starts_with(format!("GET {path} HTTP/1.1\r\n").as_bytes()));
            let _ = stream.write_all(&reply);
        });
        (addr, handle)
    }

    fn ok(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn window(body: &str, model: &str) -> Result<Option<u64>, LocalModelError> {
        let (addr, server) = serve_path("/api/ps", ok(body));
        let result = loaded_context_length(
            addr,
            &LocalModel::new(model).unwrap(),
            Duration::from_secs(2),
        );
        server.join().unwrap();
        result
    }

    // Catches the window of another loaded model, or a missing value, being
    // taken as proof that the trial's prompt fitted.
    #[test]
    fn the_loaded_window_is_read_for_the_run_model_only() {
        let body = r#"{"models":[
            {"name":"other:latest","model":"other:latest","context_length":32768},
            {"name":"llama3.1:8b","model":"llama3.1:8b","context_length":2048},
            {"name":"qwen-security:latest","model":"qwen-security:latest","context_length":4096}]}"#;
        assert_eq!(window(body, "llama3.1:8b").unwrap(), Some(2048));
        assert_eq!(window(body, "qwen-security").unwrap(), Some(4096));
        assert_eq!(window(body, "absent:1b").unwrap(), None);
        assert_eq!(
            window(r#"{"models":[{"name":"llama3.1:8b"}]}"#, "llama3.1:8b").unwrap(),
            None
        );
        assert!(matches!(
            window("not json", "llama3.1:8b"),
            Err(LocalModelError::BadReply)
        ));
    }

    #[test]
    fn installed_models_reads_a_real_http_response() {
        let body = r#"{"models":[{"name":"llama3.1:8b"},{"name":"qwen-security:latest"}]}"#;
        let (addr, server) = serve(
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .into_bytes(),
        );
        let names = installed_models(addr, Duration::from_secs(2)).unwrap();
        server.join().unwrap();
        assert_eq!(names, ["llama3.1:8b", "qwen-security:latest"]);
    }

    #[test]
    fn installed_models_accepts_chunked_responses() {
        let body = r#"{"models":[]}"#;
        let (addr, server) = serve(
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            )
            .into_bytes(),
        );
        let result = installed_models(addr, Duration::from_secs(2));
        server.join().unwrap();
        assert_eq!(result.unwrap(), Vec::<String>::new());
    }

    #[test]
    fn unreachable_ollama_is_distinct_from_bad_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        assert!(matches!(
            installed_models(addr, Duration::from_secs(1)),
            Err(LocalModelError::OllamaUnreachable(_))
        ));
    }

    #[test]
    fn malformed_http_schema_and_oversized_replies_are_rejected() {
        let mut replies = vec![
            b"garbage".to_vec(),
            b"HTTP/1.1 500 Error\r\n\r\n{}".to_vec(),
        ];
        for body in [
            "{}",
            "null",
            "{\"models\":[{}]}",
            "{\"models\":[{\"name\":\"bad name\"}]}",
        ] {
            replies.push(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .into_bytes(),
            );
        }
        replies.push(vec![b'x'; 1024 * 1024 + 1]);
        for reply in replies {
            let (addr, server) = serve(reply);
            let result = installed_models(addr, Duration::from_secs(2));
            server.join().unwrap();
            assert!(
                matches!(result, Err(LocalModelError::BadReply)),
                "{result:?}"
            );
        }
    }
}
