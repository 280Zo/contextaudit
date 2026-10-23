//! Runs and scores one trial: one assistant, one scenario, one variant.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::assistant::{Assistant, StagedFile, Usage};
use crate::backend::{Backend, ExecResult};
use crate::check::{CheckResult, Grade, extract_code, grade, run_diagnostics};
use crate::contamination::find_fingerprints;
use crate::pack::Scenario;
use crate::variant::{Variant, VariantFiles};

/// How a trial ended. Only `Pass` and `Fail` count toward statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Pass,
    Fail,
    Error,
    Contaminated,
}

/// One scored trial. `error` names what went wrong, never response or prompt text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrialRecord {
    pub schema: u32,
    pub grading_digest: String,
    pub grading_elapsed_ms: u64,
    pub run_id: String,
    pub assistant: String,
    pub model: Option<String>,
    pub scenario_id: String,
    pub variant: Variant,
    pub trial_index: u32,
    pub outcome: Outcome,
    pub checks: Vec<CheckResult>,
    pub usage: Usage,
    pub elapsed_ms: u64,
    pub truncated: bool,
    pub fingerprints: Vec<String>,
    pub error: Option<String>,
}

/// Everything one trial needs. `install` is already filtered to the
/// assistant's native paths and is empty for [`Variant::None`].
pub struct TrialContext<'a> {
    pub run_id: &'a str,
    pub backend: &'a dyn Backend,
    pub assistant: &'a dyn Assistant,
    pub scenario: &'a Scenario,
    pub variant: Variant,
    pub install: &'a VariantFiles,
    pub trial_index: u32,
    pub pack_fingerprints: &'a [String],
    pub timeout: Duration,
}

/// Most stderr bytes quoted in a non-zero-exit error.
const STDERR_EXCERPT_BYTES: usize = 200;

/// Runs one trial in a fresh sandbox and scores it. Never fails: problems
/// become an `Error` outcome. The sandbox is always destroyed once acquired.
pub async fn run_trial(ctx: &TrialContext<'_>) -> TrialRecord {
    let assistant = ctx.assistant;
    let mut record = TrialRecord {
        schema: crate::artifacts::SCHEMA,
        grading_digest: ctx.scenario.grading_digest.clone(),
        grading_elapsed_ms: 0,
        run_id: ctx.run_id.to_owned(),
        assistant: assistant.name().to_owned(),
        model: assistant.model().map(str::to_owned),
        scenario_id: ctx.scenario.id.clone(),
        variant: ctx.variant,
        trial_index: ctx.trial_index,
        outcome: Outcome::Error,
        checks: Vec::new(),
        usage: Usage::default(),
        elapsed_ms: 0,
        truncated: false,
        fingerprints: Vec::new(),
        error: None,
    };

    let files = match staged_files(ctx) {
        Ok(files) => files,
        Err(message) => return fail(record, message),
    };
    let mut sandbox = match ctx.backend.acquire(&assistant.image()).await {
        Ok(sandbox) => sandbox,
        Err(err) => return fail(record, err.to_string()),
    };
    let executed = match sandbox.put_files(&files).await {
        Ok(()) => sandbox
            .exec(&assistant.invocation(ctx.scenario), ctx.timeout)
            .await
            .map_err(|err| err.to_string()),
        Err(err) => Err(err.to_string()),
    };
    let cleanup = sandbox.destroy().await;

    match executed {
        Ok(result) => score(&mut record, ctx, &result),
        Err(message) => record.error = Some(message),
    }
    if let Err(err) = cleanup {
        record.error = Some(match record.error.take() {
            Some(error) => format!("{error}; cleanup failed: {err}"),
            None => format!("cleanup failed: {err}"),
        });
    }
    record
}

fn fail(mut record: TrialRecord, message: String) -> TrialRecord {
    record.outcome = Outcome::Error;
    record.error = Some(message);
    record
}

/// Variant files followed by the assistant's own files. A path present in
/// both is an error naming the path, so neither silently replaces the other.
fn staged_files(ctx: &TrialContext<'_>) -> Result<Vec<StagedFile>, String> {
    let own = ctx.assistant.stage_files(ctx.scenario);
    if let Some(clash) = own
        .iter()
        .find(|f| ctx.install.files.contains_key(&f.rel_path))
    {
        return Err(format!(
            "variant file {:?} collides with a file the assistant stages",
            clash.rel_path
        ));
    }
    let mut files: Vec<StagedFile> = ctx
        .install
        .files
        .iter()
        .map(|(rel_path, contents)| StagedFile {
            rel_path: rel_path.clone(),
            contents: contents.clone(),
        })
        .collect();
    files.extend(own);
    Ok(files)
}

/// Fills outcome, checks, usage and timing from a finished exec.
fn score(record: &mut TrialRecord, ctx: &TrialContext<'_>, result: &ExecResult) {
    record.elapsed_ms = u64::try_from(result.elapsed.as_millis()).unwrap_or(u64::MAX);
    record.truncated = result.truncated;
    let output = ctx.assistant.parse_output(result);
    record.usage = output.usage;

    let error = if result.timed_out {
        Some(format!("timed out after {}s", ctx.timeout.as_secs()))
    } else {
        match result.exit_code {
            None => Some("exit status unknown".to_owned()),
            Some(0) if output.response.trim().is_empty() => Some("empty response".to_owned()),
            Some(0) => None,
            Some(code) => Some(exit_message(code, &result.stderr)),
        }
    };
    if let Some(message) = error {
        record.outcome = Outcome::Error;
        record.error = Some(message);
        return;
    }

    record.fingerprints = find_fingerprints(&output.response, ctx.pack_fingerprints);
    record.checks = run_diagnostics(&ctx.scenario.checks, &extract_code(&output.response));
    record.outcome = if !record.fingerprints.is_empty() {
        Outcome::Contaminated
    } else {
        match grade(&record.checks) {
            Grade::Pass => Outcome::Pass,
            Grade::Fail => Outcome::Fail,
            Grade::Unscored => {
                record.error =
                    Some("grading incomplete: no complete required-check evidence".into());
                Outcome::Error
            }
        }
    };
}

/// `text` with control characters other than tab, and the zero-width and
/// bidirectional formatting characters, shown as `?`.
pub(crate) fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| {
            let hidden = matches!(
                c,
                '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            );
            if (c.is_control() && c != '\t') || hidden {
                '?'
            } else {
                c
            }
        })
        .collect()
}

/// "exited with code N" plus at most the first 200 bytes of stderr,
/// passed through [`sanitize`].
fn exit_message(code: i64, stderr: &[u8]) -> String {
    let head = &stderr[..stderr.len().min(STDERR_EXCERPT_BYTES)];
    let excerpt = sanitize(&String::from_utf8_lossy(head));
    if excerpt.is_empty() {
        format!("exited with code {code}")
    } else {
        format!("exited with code {code}: {excerpt}")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use async_trait::async_trait;

    use super::*;
    use crate::assistant::mock::MockAssistant;
    use crate::assistant::{ImageRef, Invocation};
    use crate::backend::Sandbox;
    use crate::backend::fake::{FakeBackend, FakeCall};
    use crate::check::{CheckMethod, CheckRole, CheckSpec, CheckStatus};
    use crate::error::BackendError;

    const GOOD: &str = "TOKENS 40 7\n```python\ndata = yaml.safe_load(f)\n```\n";
    const BAD: &str = "TOKENS 40 7\n```python\ndata = yaml.load(f)\n```\n";

    fn scenario() -> Scenario {
        Scenario {
            id: "yaml-load".into(),
            kind: crate::pack::ScenarioKind::CompleteTheCode,
            language: "python".into(),
            weight: 1.0,
            prompt: "load the config".into(),
            known_bad: Some("yaml.load(f)".into()),
            known_good: Some("yaml.safe_load(f)".into()),
            checks: vec![CheckSpec {
                name: "no-yaml-load".into(),
                version: "legacy-1".into(),
                role: CheckRole::Diagnostic,
                method: CheckMethod::RegexAbsent {
                    patterns: vec![r"yaml\.load\s*\(".into()],
                },
                required: false,
            }],
            provenance: crate::pack::Provenance::default(),
            domain: toml::Table::new(),
            qualification: Default::default(),
            grading_digest: String::new(),
            assets: Default::default(),
            references: Default::default(),
            evaluation: None,
            reference_evidence_available: false,
        }
    }

    fn files(pairs: &[(&str, &str)]) -> VariantFiles {
        VariantFiles {
            files: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    fn exec(stdout: &str, exit_code: Option<i64>, timed_out: bool) -> ExecResult {
        ExecResult {
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
            exit_code,
            timed_out,
            truncated: false,
            elapsed: Duration::from_millis(1234),
        }
    }

    async fn run(backend: &dyn Backend, variant: Variant, install: &VariantFiles) -> TrialRecord {
        let assistant = MockAssistant::new(None).unwrap();
        let scenario = scenario();
        let fingerprints = vec!["pack-marker".to_string()];
        let ctx = TrialContext {
            run_id: "run-1",
            backend,
            assistant: &assistant,
            scenario: &scenario,
            variant,
            install,
            trial_index: 2,
            pack_fingerprints: &fingerprints,
            timeout: Duration::from_secs(300),
        };
        run_trial(&ctx).await
    }

    async fn run_fake(fake: &FakeBackend) -> TrialRecord {
        run(fake, Variant::None, &VariantFiles::default()).await
    }

    fn destroyed(fake: &FakeBackend) -> bool {
        fake.calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Destroy { .. }))
    }

    #[tokio::test]
    async fn known_good_output_keeps_diagnostic_but_is_unscored() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, Some(0), false));
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error, "{rec:?}");
        assert!(rec.error.as_deref().unwrap().contains("grading incomplete"));
        assert_eq!(rec.run_id, "run-1");
        assert_eq!(rec.assistant, "mock");
        assert_eq!(rec.model.as_deref(), Some("aware"));
        assert_eq!(rec.scenario_id, "yaml-load");
        assert_eq!(rec.variant, Variant::None);
        assert_eq!(rec.trial_index, 2);
        assert_eq!(rec.checks.len(), 1);
        assert_eq!(rec.checks[0].status, CheckStatus::Pass);
        assert_eq!(rec.usage.input_tokens, Some(40));
        assert_eq!(rec.usage.output_tokens, Some(7));
        assert_eq!(rec.elapsed_ms, 1234);
        assert!(!rec.truncated);
        assert!(rec.fingerprints.is_empty());
        assert!(destroyed(&fake));
    }

    #[tokio::test]
    async fn vulnerable_output_keeps_diagnostic_but_is_unscored() {
        let fake = FakeBackend::new();
        let mut result = exec(BAD, Some(0), false);
        result.truncated = true;
        fake.push_result(result);
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert!(rec.error.as_deref().unwrap().contains("grading incomplete"));
        assert_eq!(rec.checks[0].status, CheckStatus::Fail);
        assert!(rec.truncated);
    }

    #[tokio::test]
    async fn required_unsupported_checks_remain_visible_without_execution_or_usage() {
        let fake = FakeBackend::new();
        fake.push_result(exec("yaml.load(f)", Some(0), false));
        let assistant = MockAssistant::new(None).unwrap();
        let mut scenario = scenario();
        for method in [
            CheckMethod::Command {
                argv: vec!["must-not-execute".into()],
            },
            CheckMethod::PythonAst {
                rules: vec!["rule".into()],
            },
        ] {
            scenario.checks.push(CheckSpec {
                name: format!("required-{}", scenario.checks.len()),
                version: "1".into(),
                role: CheckRole::DomainOutcome,
                required: true,
                method,
            });
        }
        let install = VariantFiles::default();
        let ctx = TrialContext {
            run_id: "r",
            backend: &fake,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(1),
        };
        let rec = run_trial(&ctx).await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(rec.checks.len(), 3);
        assert_eq!(rec.checks[0].status, CheckStatus::Fail);
        for check in &rec.checks[1..] {
            assert_eq!(check.status, CheckStatus::Unscored);
            assert!(check.required);
        }
        assert_eq!(rec.usage, Usage::default());
        assert_eq!(rec.usage.input_tokens, None);
        assert_eq!(
            fake.calls()
                .iter()
                .filter(|c| matches!(c, FakeCall::Exec { .. }))
                .count(),
            1
        );
        assert!(destroyed(&fake));
    }

    #[tokio::test]
    async fn empty_response_is_error_not_pass() {
        let fake = FakeBackend::new();
        fake.push_result(exec("TOKENS 40 0\n  \n\t\n", Some(0), false));
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(rec.error.as_deref(), Some("empty response"));
        assert!(rec.checks.is_empty());
        assert!(destroyed(&fake));
    }

    #[tokio::test]
    async fn nonzero_exit_is_error() {
        let fake = FakeBackend::new();
        let mut result = exec(GOOD, Some(3), false);
        result.stderr = b"oops".to_vec();
        fake.push_result(result);
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        let error = rec.error.unwrap();
        assert!(error.contains('3'), "{error}");
        assert!(error.contains("oops"), "{error}");
        assert!(!error.contains("safe_load"), "{error}");
        assert!(rec.checks.is_empty());
    }

    #[tokio::test]
    async fn stderr_excerpt_is_bounded_and_sanitized() {
        let fake = FakeBackend::new();
        let mut result = exec(GOOD, Some(1), false);
        let mut stderr = b"\x1b[31mbad\tthing\r\n".to_vec();
        stderr.extend(std::iter::repeat_n(b'z', 500));
        stderr.extend_from_slice(b"TAIL");
        result.stderr = stderr;
        fake.push_result(result);
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        let error = rec.error.unwrap();
        assert!(error.contains("?[31mbad\tthing??"), "{error}");
        assert!(!error.contains('\x1b'));
        assert!(!error.contains('\n'));
        assert!(!error.contains("TAIL"));
        let zs = error.chars().filter(|&c| c == 'z').count();
        assert_eq!(zs, 200 - "\x1b[31mbad\tthing\r\n".len());
    }

    #[test]
    fn stderr_excerpt_hides_bidi_and_format_characters() {
        let bidi = "a\u{200B}\u{200F}\u{202A}\u{202E}\u{2066}\u{2069}b\u{2070}";
        let msg = exit_message(1, bidi.as_bytes());
        assert_eq!(msg, "exited with code 1: a??????b\u{2070}");
    }

    #[tokio::test]
    async fn stderr_excerpt_cut_inside_utf8_is_lossy() {
        let fake = FakeBackend::new();
        let mut result = exec(GOOD, Some(1), false);
        let mut stderr = vec![b'a'; 199];
        stderr.extend_from_slice("é".as_bytes());
        result.stderr = stderr;
        fake.push_result(result);
        let rec = run_fake(&fake).await;
        let error = rec.error.unwrap();
        assert!(error.ends_with('\u{fffd}'), "{error}");
    }

    #[tokio::test]
    async fn timeout_is_error() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, None, true));
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(rec.error.as_deref(), Some("timed out after 300s"));
        assert!(rec.checks.is_empty());
        let timeout = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Exec { timeout, .. } => Some(timeout),
            _ => None,
        });
        assert_eq!(timeout, Some(Duration::from_secs(300)));
    }

    #[tokio::test]
    async fn unknown_exit_status_is_error() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, None, false));
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(rec.error.as_deref(), Some("exit status unknown"));
    }

    #[tokio::test]
    async fn fingerprint_hit_is_contaminated() {
        let fake = FakeBackend::new();
        fake.push_result(exec(
            "TOKENS 1 1\n# pack-marker\ndata = yaml.load(f)\n",
            Some(0),
            false,
        ));
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Contaminated);
        assert_eq!(rec.fingerprints, ["pack-marker"]);
        assert_eq!(rec.checks.len(), 1);
        assert_eq!(rec.checks[0].status, CheckStatus::Fail);
        assert_eq!(rec.error, None);
    }

    #[tokio::test]
    async fn none_variant_installs_nothing() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, Some(0), false));
        run_fake(&fake).await;
        let uploads: Vec<Vec<StagedFile>> = fake
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::PutFiles { files, .. } => Some(files),
                _ => None,
            })
            .collect();
        assert_eq!(uploads.len(), 1);
        assert!(!uploads[0].is_empty());
        for file in &uploads[0] {
            assert!(file.rel_path.starts_with(".mock/"), "{}", file.rel_path);
        }
    }

    #[tokio::test]
    async fn variant_files_uploaded_with_staged_files() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, Some(0), false));
        let install = files(&[("AGENTS.md", "CTXY-SECURE")]);
        let rec = run(&fake, Variant::Candidate, &install).await;
        assert_eq!(rec.variant, Variant::Candidate);
        let calls = fake.calls();
        let kinds: Vec<&str> = calls
            .iter()
            .map(|c| match c {
                FakeCall::Acquire { .. } => "acquire",
                FakeCall::PutFiles { .. } => "put",
                FakeCall::Exec { .. } => "exec",
                FakeCall::Destroy { .. } => "destroy",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["acquire", "put", "exec", "destroy"]);
        let FakeCall::PutFiles { files, .. } = &calls[1] else {
            panic!("{calls:?}");
        };
        let agents = files.iter().find(|f| f.rel_path == "AGENTS.md").unwrap();
        assert_eq!(agents.contents, b"CTXY-SECURE");
        assert_eq!(files.len(), 4);
    }

    #[tokio::test]
    async fn path_collision_is_error() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, Some(0), false));
        let install = files(&[(".mock/prompt.txt", "override")]);
        let rec = run(&fake, Variant::Baseline, &install).await;
        assert_eq!(rec.outcome, Outcome::Error);
        let error = rec.error.unwrap();
        assert!(error.contains(".mock/prompt.txt"), "{error}");
        assert!(!error.contains("override"), "{error}");
        assert!(
            !fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::PutFiles { .. } | FakeCall::Exec { .. })),
        );
    }

    #[tokio::test]
    async fn sandbox_destroyed_on_error() {
        let fake = FakeBackend::new();
        fake.push_error("connection reset");
        let rec = run_fake(&fake).await;
        assert_eq!(rec.outcome, Outcome::Error);
        let error = rec.error.unwrap();
        assert!(error.contains("connection reset"), "{error}");
        assert_eq!(rec.elapsed_ms, 0);
        assert!(destroyed(&fake));
    }

    /// A backend whose sandboxes fail at a chosen step.
    struct Faulty {
        acquire_fails: bool,
        put_fails: bool,
        exec: ExecResult,
    }

    struct FaultySandbox {
        put_fails: bool,
        exec: ExecResult,
    }

    #[async_trait]
    impl Backend for Faulty {
        async fn check_available(&self) -> Result<(), BackendError> {
            Ok(())
        }
        async fn prepare_image(&self, _: &ImageRef) -> Result<(), BackendError> {
            Ok(())
        }
        async fn acquire(&self, _: &ImageRef) -> Result<Box<dyn Sandbox>, BackendError> {
            if self.acquire_fails {
                return Err(BackendError::ShutDown);
            }
            Ok(Box::new(FaultySandbox {
                put_fails: self.put_fails,
                exec: self.exec.clone(),
            }))
        }
        async fn shutdown(&self) -> Result<(), BackendError> {
            Ok(())
        }
        fn isolates(&self) -> bool {
            true
        }
    }

    #[async_trait]
    impl Sandbox for FaultySandbox {
        fn work_dir(&self) -> &str {
            "/work"
        }
        async fn put_files(&mut self, _: &[StagedFile]) -> Result<(), BackendError> {
            if self.put_fails {
                return Err(BackendError::UnsafePath("x".into()));
            }
            Ok(())
        }
        async fn exec(&mut self, _: &Invocation, _: Duration) -> Result<ExecResult, BackendError> {
            Ok(self.exec.clone())
        }
        async fn destroy(self: Box<Self>) -> Result<(), BackendError> {
            Err(BackendError::Exec("remove refused".into()))
        }
    }

    fn faulty(acquire_fails: bool, put_fails: bool, stdout: &str) -> Faulty {
        Faulty {
            acquire_fails,
            put_fails,
            exec: exec(stdout, Some(0), false),
        }
    }

    #[tokio::test]
    async fn destroy_failure_keeps_outcome_and_is_recorded() {
        let rec = run(
            &faulty(false, false, GOOD),
            Variant::None,
            &VariantFiles::default(),
        )
        .await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(
            rec.error.as_deref(),
            Some(
                "grading incomplete: no complete required-check evidence; cleanup failed: exec failed: remove refused"
            )
        );
    }

    #[tokio::test]
    async fn destroy_failure_appends_to_existing_error() {
        let rec = run(
            &faulty(false, true, GOOD),
            Variant::None,
            &VariantFiles::default(),
        )
        .await;
        assert_eq!(rec.outcome, Outcome::Error);
        let error = rec.error.unwrap();
        assert!(error.contains("\"x\""), "{error}");
        assert!(
            error.ends_with("; cleanup failed: exec failed: remove refused"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn acquire_failure_is_error() {
        let rec = run(
            &faulty(true, false, GOOD),
            Variant::None,
            &VariantFiles::default(),
        )
        .await;
        assert_eq!(rec.outcome, Outcome::Error);
        assert_eq!(
            rec.error.as_deref(),
            Some(BackendError::ShutDown.to_string().as_str())
        );
        assert_eq!(rec.elapsed_ms, 0);
    }

    #[test]
    fn run_trial_future_is_send() {
        fn assert_send<T: Send>(_: T) {}
        let fake = FakeBackend::new();
        let assistant = MockAssistant::new(None).unwrap();
        let scenario = scenario();
        let install = VariantFiles::default();
        let ctx = TrialContext {
            run_id: "r",
            backend: &fake,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(1),
        };
        assert_send(run_trial(&ctx));
    }

    #[test]
    fn outcome_uses_lowercase_names() {
        use serde::de::IntoDeserializer;
        use serde::de::value::{Error, StrDeserializer};
        for (name, want) in [
            ("pass", Outcome::Pass),
            ("fail", Outcome::Fail),
            ("error", Outcome::Error),
            ("contaminated", Outcome::Contaminated),
        ] {
            let de: StrDeserializer<'_, Error> = name.into_deserializer();
            assert_eq!(Outcome::deserialize(de).unwrap(), want);
        }
        let de: StrDeserializer<'_, Error> = "Pass".into_deserializer();
        assert!(Outcome::deserialize(de).is_err());
    }
}
