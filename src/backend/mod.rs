use std::time::Duration;

/// The captured result of running an assistant invocation.
#[derive(Debug, Clone)]
pub struct ExecResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i64>,
    pub timed_out: bool,
    pub truncated: bool,
    pub elapsed: Duration,
}
