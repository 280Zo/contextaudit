//! Bounded schema-1 messages for a checker running apart from candidate code.

use std::io::{self, Write};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::CheckExecution;
use crate::check::{CheckMethod, CheckResult, CheckRole, CheckSpec, CheckStatus};
use crate::error::EvaluationError;

pub const SCHEMA: u32 = 1;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const MAX_STREAM_BYTES: usize = 64 * 1024;
pub const MAX_REASON_BYTES: usize = 1024;
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
pub const EVALUATION_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRequest {
    pub schema: u32,
    pub check_name: String,
    pub check_version: String,
    pub candidate_workspace: String,
    pub candidate_endpoint: String,
    pub artifact_dir: String,
    pub config: Value,
}

impl CommandRequest {
    /// The backend supplies its private candidate alias, not a URL from a pack.
    pub fn new(
        spec: &CheckSpec,
        candidate_alias: &str,
        config: Value,
    ) -> Result<Self, EvaluationError> {
        validate_check(spec)?;
        if !safe_alias(candidate_alias) {
            return Err(EvaluationError::InvalidRequest("invalid candidate alias"));
        }
        Ok(Self {
            schema: SCHEMA,
            check_name: spec.name.clone(),
            check_version: spec.version.clone(),
            candidate_workspace: "/candidate".into(),
            candidate_endpoint: format!("http://{candidate_alias}:8765"),
            artifact_dir: "/artifacts".into(),
            config,
        })
    }

    /// Rechecks public fields and caps serialization itself, not just its result.
    pub fn encode(&self) -> Result<Vec<u8>, EvaluationError> {
        let alias = self
            .candidate_endpoint
            .strip_prefix("http://")
            .and_then(|s| s.strip_suffix(":8765"));
        if self.schema != SCHEMA
            || !safe_id(&self.check_name)
            || !safe_id(&self.check_version)
            || self.candidate_workspace != "/candidate"
            || self.artifact_dir != "/artifacts"
            || !alias.is_some_and(safe_alias)
        {
            return Err(EvaluationError::InvalidRequest("invalid message layout"));
        }
        encode_bounded(self, MAX_REQUEST_BYTES)
    }
}

pub(crate) fn encode_bounded<T: Serialize>(
    value: &T,
    limit: usize,
) -> Result<Vec<u8>, EvaluationError> {
    let mut writer = RequestBytes {
        bytes: Vec::new(),
        limit,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| EvaluationError::RequestTooLarge)?;
    Ok(writer.bytes)
}

struct RequestBytes {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for RequestBytes {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit - self.bytes.len() {
            return Err(io::Error::other("checker request too large"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandResponse {
    pub schema: u32,
    pub check_name: String,
    pub check_version: String,
    pub status: CheckStatus,
    pub reason_code: String,
    pub detail: Option<String>,
    pub tests_run: u32,
}

/// These are literal arguments for an in-image executable, never a shell string.
pub fn validate_argv(argv: &[String]) -> Result<(), EvaluationError> {
    if argv.is_empty()
        || argv.len() > 32
        || !argv[0].starts_with('/')
        || argv
            .iter()
            .any(|arg| arg.len() > 4096 || arg.contains('\0'))
    {
        Err(EvaluationError::InvalidRequest("invalid command arguments"))
    } else {
        Ok(())
    }
}

pub fn validate_check(spec: &CheckSpec) -> Result<(), EvaluationError> {
    if !safe_id(&spec.name)
        || !safe_id(&spec.version)
        || (spec.required && spec.role == CheckRole::Diagnostic)
    {
        return Err(EvaluationError::InvalidRequest(
            "invalid check identity or role",
        ));
    }
    match &spec.method {
        CheckMethod::Command { argv } => validate_argv(argv),
        CheckMethod::PythonAst { rules }
            if spec.role == CheckRole::Diagnostic && !rules.is_empty() =>
        {
            Ok(())
        }
        _ => Err(EvaluationError::InvalidRequest(
            "unsupported executable check",
        )),
    }
}

/// Failure paths use fixed explanations, never captured process output.
pub fn decode_result(spec: &CheckSpec, execution: &CheckExecution) -> CheckResult {
    let exec = &execution.exec;
    let image_valid = execution
        .image_digest
        .strip_prefix("sha256:")
        .is_some_and(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()));
    let mut result = CheckResult {
        name: spec.name.clone(),
        version: spec.version.clone(),
        role: spec.role,
        required: spec.required,
        status: CheckStatus::Unscored,
        detail: None,
        elapsed_ms: u64::try_from(exec.elapsed.as_millis()).unwrap_or(u64::MAX),
        image_digest: image_valid.then(|| execution.image_digest.clone()),
        tests_run: None,
    };
    if validate_check(spec).is_err() {
        return failed(result, "invalid executable check specification");
    }
    if execution.name != spec.name || execution.version != spec.version || !image_valid {
        return failed(result, "checker execution identity mismatch");
    }
    if execution.setup_error.is_some() {
        return failed(result, "checker setup failed before the check could run");
    }
    if exec.stdout.len() > MAX_STREAM_BYTES
        || exec.stderr.len() > MAX_STREAM_BYTES
        || exec.truncated
    {
        return failed(result, "checker output exceeded its limit or was truncated");
    }
    if exec.timed_out || exec.elapsed > CHECK_TIMEOUT || exec.exit_code != Some(0) {
        return failed(result, "checker execution did not complete successfully");
    }
    // Deserialize original bytes directly: Serde rejects duplicate known fields,
    // unknown fields, malformed UTF-8 and trailing objects/text. No Value map.
    let Ok(response) = serde_json::from_slice::<CommandResponse>(&exec.stdout) else {
        return failed(result, "malformed checker response");
    };
    if response.schema != SCHEMA
        || response.check_name != spec.name
        || response.check_version != spec.version
        || !safe_id(&response.reason_code)
    {
        return failed(result, "checker response identity or schema mismatch");
    }
    if response.status != CheckStatus::Unscored
        && spec.role != CheckRole::Diagnostic
        && response.tests_run == 0
    {
        return failed(result, "checker reported no executed tests");
    }
    result.tests_run = Some(response.tests_run);
    result.status = response.status;
    result.detail = Some(if response.status == CheckStatus::Unscored {
        // The code is a validated fixed identifier; the free-text detail is not shown.
        format!(
            "checker reported an unscored result ({})",
            response.reason_code
        )
    } else {
        bounded_reason(&response.reason_code, response.detail.as_deref())
    });
    result
}

fn failed(mut result: CheckResult, reason: &'static str) -> CheckResult {
    result.detail = Some(reason.into());
    result
}

pub(crate) fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn safe_alias(value: &str) -> bool {
    (value == "candidate" || value.starts_with("candidate-"))
        && value.len() <= 63
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.as_bytes()[value.len() - 1].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn bounded_reason(code: &str, detail: Option<&str>) -> String {
    let text = match detail {
        Some(detail) if !detail.is_empty() => format!("{code}: {detail}"),
        _ => code.to_owned(),
    };
    let mut text = crate::trial::sanitize(&text);
    if text.len() > MAX_REASON_BYTES {
        let mut end = MAX_REASON_BYTES - 3;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("...");
    }
    text
}
