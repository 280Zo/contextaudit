//! Text inference through a private, host-side OpenCode process.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::Stdio;
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};

use crate::error::BackendError;

pub(crate) const MAX_PROMPT: usize = 512 * 1024;
const MAX_RESPONSE: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct HostedModel {
    #[serde(rename = "providerID")]
    provider: String,
    id: String,
}

impl HostedModel {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        let (provider, id) = value.split_once('/')?;
        if provider.is_empty()
            || !provider
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            || crate::local_model::LocalModel::new(id).is_err()
        {
            return None;
        }
        Some(Self {
            provider: provider.into(),
            id: id.into(),
        })
    }
}

fn error(message: &'static str) -> BackendError {
    BackendError::Network(message.into())
}

pub(crate) struct HostService {
    process: tokio::sync::Mutex<Option<(Child, tokio::task::JoinHandle<()>)>>,
    _work: tempfile::TempDir,
    addr: SocketAddrV4,
    auth: String,
    catalog_path: String,
    closed: tokio_util::sync::CancellationToken,
}

impl HostService {
    pub(crate) async fn open() -> Result<Self, BackendError> {
        let config = tokio::time::timeout(Duration::from_secs(10), async {
            let mut child = Command::new("opencode")
                .args(["debug", "paths", "config"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .ok()?;
            let mut data = Vec::new();
            child
                .stdout
                .take()?
                .take(8193)
                .read_to_end(&mut data)
                .await
                .ok()?;
            (data.len() <= 8192 && child.wait().await.ok()?.success()).then_some(data)
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(|| error("cannot locate the host OpenCode config"))?;
        let config = std::str::from_utf8(&config)
            .map_err(|_| error("invalid host OpenCode config location"))?
            .trim();
        if !std::path::Path::new(config).is_absolute() || config.chars().any(char::is_control) {
            return Err(error("invalid host OpenCode config location"));
        }
        let catalog_path = format!(
            "/api/model?location%5Bdirectory%5D={}",
            percent_encode(config)
        );
        let work =
            tempfile::tempdir().map_err(|_| error("cannot create private OpenCode work folder"))?;
        let password =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let mut child = Command::new("opencode")
            .args(["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"])
            .current_dir(work.path())
            .env("OPENCODE_PASSWORD", &password)
            .env("OPENCODE_SERVER_PASSWORD", &password)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| error("cannot start private host OpenCode server"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| error("OpenCode readiness output unavailable"))?;
        let mut output = BufReader::new(stdout).take(4096);
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(15), output.read_line(&mut line))
            .await
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| error("private host OpenCode server did not start"))?;
        let addr = line
            .ends_with('\n')
            .then(|| server_address(&line))
            .flatten()
            .ok_or_else(|| error("invalid private OpenCode server address"))?;
        let mut output = output.into_inner();
        let drain = tokio::spawn(async move {
            let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await;
        });
        Ok(Self {
            process: tokio::sync::Mutex::new(Some((child, drain))),
            _work: work,
            addr,
            catalog_path,
            auth: base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}")),
            closed: Default::default(),
        })
    }

    pub(crate) async fn close(&self) -> Result<(), BackendError> {
        self.closed.cancel();
        let Some((mut child, drain)) = self.process.lock().await.take() else {
            return Ok(());
        };
        drop(child.stdin.take());
        let result = match tokio::time::timeout(Duration::from_secs(5), child.wait()).await {
            Ok(Ok(_)) => Ok(()),
            _ => child
                .kill()
                .await
                .map_err(|_| error("cannot stop private OpenCode server")),
        };
        drain.abort();
        let _ = drain.await;
        result
    }

    pub(crate) async fn ready(&self, model: &HostedModel) -> Result<(), BackendError> {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let value = self
                    .request(&self.catalog_path, None, Duration::from_secs(5), &mut false)
                    .await?;
                let rows = value["data"]
                    .as_array()
                    .ok_or_else(|| error("invalid OpenCode model catalog"))?;
                if rows.iter().any(|row| {
                    row["providerID"] == model.provider
                        && row["id"] == model.id
                        && row["enabled"] == true
                }) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
        })
        .await
        .map_err(|_| error("selected hosted model is unavailable in the global OpenCode catalog"))?
    }

    pub(crate) async fn generate(
        &self,
        model: &HostedModel,
        prompt: &str,
        timeout: Duration,
        dispatched: &mut bool,
    ) -> Result<String, BackendError> {
        if prompt.is_empty() || prompt.len() > MAX_PROMPT {
            return Err(error("hosted trial prompt is empty or too large"));
        }
        let body = serde_json::json!({ "model": model, "prompt": prompt }).to_string();
        let reply = self
            .request(
                "/api/experimental/generate/text",
                Some(&body),
                timeout,
                dispatched,
            )
            .await?;
        reply["data"]["text"]
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| error("hosted OpenCode returned no text"))
    }

    async fn request(
        &self,
        path: &str,
        body: Option<&str>,
        timeout: Duration,
        dispatched: &mut bool,
    ) -> Result<serde_json::Value, BackendError> {
        let request = tokio::time::timeout(timeout, async {
            let mut stream = TcpStream::connect(self.addr).await?;
            let (method, body) = body.map_or(("GET", ""), |body| ("POST", body));
            let header = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Basic {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                self.addr,
                self.auth,
                body.len(),
            );
            stream.write_all(header.as_bytes()).await?;
            stream.write_all(body.as_bytes()).await?;
            *dispatched = method == "POST";
            read_response(stream).await
        });
        let result = tokio::select! {
            biased;
            _ = self.closed.cancelled() => return Err(BackendError::ShutDown),
            result = request => result,
        };
        let reply = result
            .map_err(|_| error("host OpenCode request timed out"))?
            .map_err(|_| error("host OpenCode connection failed or returned invalid HTTP"))?;
        if reply.len() > MAX_RESPONSE {
            return Err(error("host OpenCode response is too large"));
        }
        let data = crate::local_model::http_body(&reply)
            .ok_or_else(|| error("host OpenCode refused the request or returned invalid HTTP"))?;
        serde_json::from_slice(&data).map_err(|_| error("host OpenCode returned invalid JSON"))
    }
}

async fn read_response(stream: impl tokio::io::AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut reader = BufReader::new(stream).take((MAX_RESPONSE + 1) as u64);
    let mut data = Vec::new();
    while reader.read_until(b'\n', &mut data).await? != 0 {
        if data.ends_with(b"\r\n\r\n") {
            let header = std::str::from_utf8(&data)
                .map_err(|_| std::io::Error::other("invalid HTTP header"))?;
            let fields = || header.lines().filter_map(|line| line.split_once(':'));
            let length = fields()
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<u64>().ok());
            let chunked = fields().any(|(name, value)| {
                name.eq_ignore_ascii_case("transfer-encoding")
                    && value.trim().eq_ignore_ascii_case("chunked")
            });
            match length {
                Some(length) if length <= reader.limit() => {
                    reader.take(length).read_to_end(&mut data).await?;
                }
                Some(_) => return Err(std::io::Error::other("oversized HTTP response")),
                None if chunked => read_chunks(&mut reader, &mut data).await?,
                None => {
                    reader.read_to_end(&mut data).await?;
                }
            }
            break;
        }
        if data.len() > 64 * 1024 {
            return Err(std::io::Error::other("oversized HTTP header"));
        }
    }
    Ok(data)
}

async fn read_chunks(
    reader: &mut (impl tokio::io::AsyncBufRead + Unpin),
    data: &mut Vec<u8>,
) -> std::io::Result<()> {
    loop {
        let start = data.len();
        reader.read_until(b'\n', data).await?;
        let line = data[start..]
            .strip_suffix(b"\r\n")
            .ok_or_else(|| std::io::Error::other("incomplete HTTP chunk header"))?;
        let size = crate::local_model::http_chunk_size(line)
            .ok_or_else(|| std::io::Error::other("invalid HTTP chunk size"))?;
        if size == 0 {
            loop {
                let start = data.len();
                reader.read_until(b'\n', data).await?;
                let trailer = data[start..]
                    .strip_suffix(b"\r\n")
                    .ok_or_else(|| std::io::Error::other("incomplete HTTP chunk trailer"))?;
                if trailer.is_empty() {
                    return Ok(());
                }
            }
        }
        let end = data
            .len()
            .checked_add(size)
            .and_then(|n| n.checked_add(2))
            .filter(|&end| end <= MAX_RESPONSE)
            .ok_or_else(|| std::io::Error::other("oversized HTTP chunk"))?;
        let start = data.len();
        data.resize(end, 0);
        reader.read_exact(&mut data[start..]).await?;
        if !data.ends_with(b"\r\n") {
            return Err(std::io::Error::other("invalid HTTP chunk terminator"));
        }
    }
}

fn server_address(line: &str) -> Option<SocketAddrV4> {
    let json: serde_json::Value = serde_json::from_str(line).ok()?;
    let addr: SocketAddrV4 = json["url"]
        .as_str()?
        .strip_prefix("http://")?
        .parse()
        .ok()?;
    (addr.ip() == &Ipv4Addr::LOCALHOST && addr.port() != 0).then_some(addr)
}

fn percent_encode(value: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte.into());
        } else {
            write!(out, "%{byte:02X}").expect("writing to a string");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_exact_selector_and_loopback_server() {
        let wanted = HostedModel::parse("openai/gpt-6.2-astra-fast").unwrap();
        assert_eq!(
            serde_json::to_value(wanted).unwrap(),
            serde_json::json!({"providerID":"openai","id":"gpt-6.2-astra-fast"})
        );
        assert!(HostedModel::parse("gpt-6.2-astra").is_none());
        assert!(HostedModel::parse("openai\r\n/gpt").is_none());
        assert!(server_address(r#"{"url":"http://127.0.0.1:1234"}"#).is_some());
        assert!(server_address(r#"{"url":"http://0.0.0.0:1234"}"#).is_none());
        assert!(server_address(r#"{"url":"http://127.0.0.1:1234/"}"#).is_none());
        assert_eq!(percent_encode("/tmp/x y"), "%2Ftmp%2Fx%20y");
    }

    #[tokio::test]
    async fn content_length_does_not_require_the_server_to_close() {
        let (client, mut server) = tokio::io::duplex(128);
        let expected = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}";
        server.write_all(expected).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_millis(250), read_response(client))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(reply, expected);
    }

    #[tokio::test]
    async fn chunked_response_with_trailers_does_not_require_eof() {
        let (client, mut server) = tokio::io::duplex(256);
        server.write_all(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2;fixture=yes\r\n{}\r\n0\r\nX-Fixture: yes\r\n\r\n",
        ).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_millis(250), read_response(client))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::local_model::http_body(&reply).as_deref(),
            Some(b"{}".as_slice())
        );
    }

    #[tokio::test]
    async fn rejected_inference_remains_counted_and_shutdown_refuses_more() {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let std::net::SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            panic!("expected IPv4");
        };
        let fixture = tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            let request = read_response(&mut client).await.unwrap();
            assert!(request.starts_with(b"POST /api/experimental/generate/text HTTP/1.1\r\n"));
            client
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 2\r\n\r\n{}")
                .await
                .unwrap();
        });
        let service = HostService {
            process: Default::default(),
            _work: tempfile::tempdir().unwrap(),
            addr,
            auth: "synthetic-auth".into(),
            catalog_path: String::new(),
            closed: Default::default(),
        };
        let model = HostedModel::parse("fixture/model").unwrap();
        let mut dispatched = false;
        assert!(
            service
                .generate(
                    &model,
                    "fixture prompt",
                    Duration::from_secs(2),
                    &mut dispatched
                )
                .await
                .is_err()
        );
        assert!(dispatched);
        fixture.await.unwrap();
        service.close().await.unwrap();
        let mut dispatched = false;
        assert!(matches!(
            service
                .generate(
                    &model,
                    "fixture prompt",
                    Duration::from_secs(2),
                    &mut dispatched
                )
                .await,
            Err(BackendError::ShutDown)
        ));
        assert!(!dispatched);
    }
}
