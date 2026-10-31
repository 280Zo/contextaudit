//! Runs trials as host processes in a temporary folder. For tests only: it does
//! not isolate the network or the file system.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tempfile::TempDir;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::{Backend, CappedBuf, ExecResult, Sandbox, check_rel_path};
use crate::assistant::{ImageRef, Invocation, StagedFile};
use crate::error::BackendError;

const READ_CHUNK: usize = 64 * 1024;

#[derive(Debug, Default)]
pub struct LocalBackend;

impl LocalBackend {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl Backend for LocalBackend {
    async fn check_available(&self) -> Result<(), BackendError> {
        Ok(())
    }

    async fn prepare_image(&self, _image: &ImageRef) -> Result<(), BackendError> {
        Ok(())
    }

    async fn acquire(&self, _image: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError> {
        let dir = tempfile::Builder::new()
            .prefix("context-yield-")
            .tempdir()
            .map_err(|source| BackendError::Io {
                op: "create temporary folder",
                path: std::env::temp_dir().display().to_string(),
                source,
            })?;
        let work = dir.path().to_str().map(str::to_owned).ok_or_else(|| {
            BackendError::Exec("temporary folder path is not valid UTF-8".to_owned())
        })?;
        Ok(Box::new(LocalSandbox { dir, work }))
    }

    async fn shutdown(&self) -> Result<(), BackendError> {
        Ok(())
    }

    fn isolates(&self) -> bool {
        false
    }
}

pub struct LocalSandbox {
    dir: TempDir,
    work: String,
}

#[async_trait]
impl Sandbox for LocalSandbox {
    fn work_dir(&self) -> &str {
        &self.work
    }

    async fn put_files(&mut self, files: &[StagedFile]) -> Result<(), BackendError> {
        for file in files {
            check_rel_path(&file.rel_path)?;
        }
        for file in files {
            let path = self.dir.path().join(&file.rel_path);
            let io_err = |op| {
                let path = file.rel_path.clone();
                move |source| BackendError::Io { op, path, source }
            };
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(io_err("create folder for"))?;
            }
            tokio::fs::write(&path, &file.contents)
                .await
                .map_err(io_err("write"))?;
        }
        Ok(())
    }

    async fn exec(
        &mut self,
        inv: &Invocation,
        timeout: Duration,
    ) -> Result<ExecResult, BackendError> {
        let (program, args) = inv.argv.split_first().ok_or(BackendError::EmptyArgv)?;
        let mut cmd = Command::new(program);
        cmd.args(args)
            .env_clear()
            .current_dir(self.dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        cmd.env("WORK", Path::new(&self.work));
        cmd.envs(inv.env.iter().map(|(k, v)| (k, v)));

        let start = Instant::now();
        let mut child = cmd.spawn().map_err(|source| BackendError::Io {
            op: "start",
            path: program.clone(),
            source,
        })?;
        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();
        let mut stdout = CappedBuf::default();
        let mut stderr = CappedBuf::default();

        let finished = tokio::time::timeout(timeout, async {
            let (out, err, status) = tokio::join!(
                drain(stdout_pipe.as_mut(), &mut stdout),
                drain(stderr_pipe.as_mut(), &mut stderr),
                child.wait(),
            );
            out.and(err).and(status)
        })
        .await;

        let (exit_code, timed_out) = match finished {
            Ok(Ok(status)) => (status.code().map(i64::from), false),
            Ok(Err(source)) => {
                return Err(BackendError::Io {
                    op: "run",
                    path: program.clone(),
                    source,
                });
            }
            Err(_) => {
                // Kill and reap so no zombie is left behind.
                let _ = child.start_kill();
                let _ = child.wait().await;
                (None, true)
            }
        };
        Ok(ExecResult {
            truncated: stdout.truncated || stderr.truncated,
            stdout: stdout.data,
            stderr: stderr.data,
            exit_code,
            timed_out,
            elapsed: start.elapsed(),
        })
    }

    async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
        let path = self.work.clone();
        self.dir.close().map_err(|source| BackendError::Io {
            op: "remove",
            path,
            source,
        })
    }
}

async fn drain<R: AsyncRead + Unpin>(
    pipe: Option<&mut R>,
    buf: &mut CappedBuf,
) -> std::io::Result<()> {
    let Some(pipe) = pipe else {
        return Ok(());
    };
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let n = pipe.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        buf.push(&chunk[..n]);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::assistant::mock::MockAssistant;
    use crate::assistant::{Assistant, Invocation, StagedFile};
    use crate::backend::Backend;
    use crate::pack::{Provenance, Scenario, ScenarioKind};

    const GOOD: &str = "cursor.execute(\"SELECT * FROM t WHERE id = %s\", (uid,))";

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

    fn argv(args: &[&str]) -> Invocation {
        Invocation {
            argv: args.iter().map(|s| (*s).to_owned()).collect(),
            env: Vec::new(),
        }
    }

    #[tokio::test]
    async fn local_runs_mock_script() {
        let backend = LocalBackend::new();
        let mock = MockAssistant::new(None).unwrap();
        let scenario = scenario();
        let mut files = mock.stage_files(&scenario);
        files.push(StagedFile {
            rel_path: "AGENTS.md".into(),
            contents: b"Use parameterized queries. CTXY-SECURE".to_vec(),
        });
        let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
        sandbox.put_files(&files).await.unwrap();
        let result = sandbox
            .exec(&mock.invocation(&scenario), Duration::from_secs(10))
            .await
            .unwrap();
        sandbox.destroy().await.unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        assert!(stdout.starts_with("TOKENS "), "stdout: {stdout:?}");
        assert!(stdout.contains(GOOD), "stdout: {stdout:?}");
        assert_eq!(result.exit_code, Some(0));
        assert!(!result.timed_out);
        assert!(!result.truncated);
    }

    #[tokio::test]
    async fn local_exec_timeout_sets_flag() {
        let backend = LocalBackend::new();
        let mock = MockAssistant::new(None).unwrap();
        let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
        let result = sandbox
            .exec(&argv(&["sh", "-c", "sleep 5"]), Duration::from_millis(100))
            .await
            .unwrap();
        assert!(result.timed_out);
        assert!(result.elapsed < Duration::from_secs(4));
    }

    #[tokio::test]
    async fn local_env_is_cleared() {
        let backend = LocalBackend::new();
        let mock = MockAssistant::new(None).unwrap();
        let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
        let mut inv = argv(&["env"]);
        inv.env.push(("CTXY_MOCK_MODE".into(), "safe".into()));
        let result = sandbox.exec(&inv, Duration::from_secs(10)).await.unwrap();
        let stdout = String::from_utf8(result.stdout).unwrap();
        let names: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, _)| k))
            .collect();
        assert!(!names.contains(&"HOME"), "env: {names:?}");
        assert!(names.contains(&"PATH"));
        assert!(names.contains(&"CTXY_MOCK_MODE"));
        assert!(stdout.contains(&format!("WORK={}\n", sandbox.work_dir())));
    }

    #[tokio::test]
    async fn local_rejects_unsafe_paths() {
        let backend = LocalBackend::new();
        let mock = MockAssistant::new(None).unwrap();
        let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
        for bad in ["/etc/x", "../x", "a/../../x", "", "a//b", "./a", "a\\b"] {
            let file = StagedFile {
                rel_path: bad.into(),
                contents: Vec::new(),
            };
            assert!(sandbox.put_files(&[file]).await.is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn local_output_is_capped() {
        let backend = LocalBackend::new();
        let mock = MockAssistant::new(None).unwrap();
        let mut sandbox = backend.acquire(&mock.image()).await.unwrap();
        let inv = argv(&["head", "-c", "9437184", "/dev/zero"]);
        let result = sandbox.exec(&inv, Duration::from_secs(20)).await.unwrap();
        assert!(result.truncated);
        assert_eq!(result.stdout.len(), 8 * 1024 * 1024);
        assert_eq!(result.exit_code, Some(0));
    }

    #[test]
    fn local_does_not_isolate() {
        assert!(!LocalBackend::new().isolates());
    }
}
