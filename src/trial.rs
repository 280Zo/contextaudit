//! Runs and scores one trial: one assistant, one scenario, one variant.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::assistant::{Assistant, StagedFile, Usage};
use crate::backend::{Backend, ExecResult};
use crate::candidate::{CandidateBundle, CandidateError};
use crate::check::{
    CheckMethod, CheckResult, CheckStatus, Grade, extract_code, grade, run_diagnostics,
};
use crate::contamination::find_fingerprints;
use crate::error::BackendError;
use crate::evaluation::protocol::decode_result;
use crate::network::NetworkEvidence;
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
    /// What the network relay allowed and refused; absent without a relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkEvidence>,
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
    /// Recipe-pinned check images the run already found on this machine.
    pub resolved_images: &'a crate::evaluation::ResolvedImages,
}

/// Most stderr bytes quoted in a non-zero-exit error.
const STDERR_EXCERPT_BYTES: usize = 200;

/// Runs one trial in a fresh sandbox and scores it. Never fails: problems
/// become an `Error` outcome. The sandbox is always destroyed once acquired.
pub async fn run_trial(ctx: &TrialContext<'_>) -> TrialRecord {
    run_trial_with_answer(ctx).await.0
}

/// [`run_trial`], plus the assistant's answer text (with every secret
/// removed) whenever the assistant produced one.
pub async fn run_trial_with_answer(ctx: &TrialContext<'_>) -> (TrialRecord, Option<String>) {
    let (mut record, answer) = run_trial_unscrubbed(ctx).await;
    let secrets = ctx.assistant.secrets();
    record.error = record.error.map(|error| scrub(&error, &secrets));
    let answer = answer
        .filter(|text| !text.trim().is_empty())
        .map(|text| scrub(&text, &secrets));
    (record, answer)
}

/// Replaces every occurrence of each secret with a fixed marker.
fn scrub(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(text.to_owned(), |text, secret| {
            text.replace(secret.as_str(), "[redacted]")
        })
}

async fn run_trial_unscrubbed(ctx: &TrialContext<'_>) -> (TrialRecord, Option<String>) {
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
        network: None,
    };

    let files = match staged_files(ctx) {
        Ok(files) => files,
        Err(message) => return (fail(record, message), None),
    };
    let policy = assistant.network_policy();
    let local_model = assistant.local_model();
    let hosted_model = assistant.hosted_model();
    let acquired = if let Some(model) = hosted_model {
        ctx.backend
            .acquire_hosted_model(&assistant.image(), model)
            .await
    } else {
        match (&local_model, &policy) {
            (Some(model), _) => {
                ctx.backend
                    .acquire_local_model(&assistant.image(), model)
                    .await
            }
            (None, Some(policy)) => {
                ctx.backend
                    .acquire_networked(&assistant.image(), policy)
                    .await
            }
            (None, None) => ctx.backend.acquire(&assistant.image()).await,
        }
    };
    let mut sandbox = match acquired {
        Ok(sandbox) => sandbox,
        Err(err) => return (fail(record, err.to_string()), None),
    };
    let mut hosted_exec_start = None;
    let executed = match sandbox.put_files(&files).await {
        Ok(()) => {
            hosted_exec_start = hosted_model.map(|_| std::time::Instant::now());
            sandbox
                .exec(&assistant.invocation(ctx.scenario), ctx.timeout)
                .await
                .map_err(|err| err.to_string())
        }
        Err(err) => Err(err.to_string()),
    };
    let hosted_exec_elapsed = hosted_exec_start.map(|start| start.elapsed());
    // Read before the sandbox goes away; without evidence a networked trial is not trusted.
    let mut evidence_error = None;
    if policy.is_some() || local_model.is_some() || hosted_model.is_some() {
        match sandbox.network_evidence().await {
            Ok(evidence) => record.network = evidence,
            Err(err) => evidence_error = Some(format!("network evidence unavailable: {err}")),
        }
    }
    // A local model server can silently cut a prompt that exceeds its window,
    // hiding the context file. Read the window it actually used while the
    // model is still loaded.
    let window = match &local_model {
        Some(model) if executed.is_ok() => Some(ctx.backend.local_model_context(model).await),
        _ => None,
    };
    let cleanup = sandbox.destroy().await;

    let mut answer = None;
    match executed {
        Ok(result) => {
            answer = Some(assistant.parse_output(&result).response);
            // The assistant's environment is already gone; grading runs apart.
            if let Some(bundle) = score(&mut record, ctx, &result) {
                grade_independently(&mut record, ctx, bundle).await;
            }
        }
        Err(message) => {
            if let Some(elapsed) = hosted_exec_elapsed {
                record.elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
            }
            record.error = Some(message);
        }
    }
    if let Some(window) = window
        && let Some(message) = window_problem(window, &record.usage)
    {
        record.outcome = Outcome::Error;
        record.error = Some(message);
    }
    if let Some(message) = evidence_error {
        record.outcome = Outcome::Error;
        record.error = Some(match record.error.take() {
            Some(error) => format!("{error}; {message}"),
            None => message,
        });
    }
    if let Err(err) = cleanup {
        record.error = Some(match record.error.take() {
            Some(error) => format!("{error}; cleanup failed: {err}"),
            None => format!("cleanup failed: {err}"),
        });
    }
    (record, answer)
}

/// Why a local trial cannot be trusted to have shown the model its whole
/// prompt, or `None` when the tokens used stay clearly inside the window.
fn window_problem(window: Result<Option<u64>, BackendError>, usage: &Usage) -> Option<String> {
    let window = match window {
        Ok(Some(window)) if window > 0 => window,
        Ok(_) => {
            return Some(
                "the model server did not report its context window, so the whole prompt \
                 cannot be confirmed to have fitted"
                    .into(),
            );
        }
        Err(error) => return Some(format!("context window check failed: {error}")),
    };
    let used = usage
        .total_input_tokens()
        .unwrap_or(0)
        .saturating_add(usage.output_tokens.unwrap_or(0));
    // Within 5% of the window, the server may already have cut the prompt.
    (used.saturating_mul(100) >= window.saturating_mul(95)).then(|| {
        format!(
            "the trial used {used} tokens of the model's {window}-token context window; \
             the server may have cut the prompt, so the trial is not scored"
        )
    })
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

/// Start of `TrialRecord::error` for an answer with nothing usable to grade.
/// Summaries count these apart from security failures.
pub const UNUSABLE_ANSWER: &str = "answer had no usable code";

/// Fills outcome, checks, usage and timing from a finished exec. Returns the
/// converted answer when independent checks still have to decide the outcome.
fn score(
    record: &mut TrialRecord,
    ctx: &TrialContext<'_>,
    result: &ExecResult,
) -> Option<CandidateBundle> {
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
        return None;
    }

    record.fingerprints = find_fingerprints(&output.response, ctx.pack_fingerprints);
    let mut pending = None;
    let mut unusable = false;
    let project_dir = ctx.scenario.project_dir.as_deref();
    let code = if let (Some(_), Some(project_dir)) = (&ctx.scenario.evaluation, project_dir) {
        let project = ctx.scenario.project_files();
        match crate::candidate::from_project_reply(&output.response, project_dir, &project) {
            // Diagnostics (such as whether the reply mentions a flaw) read
            // the whole reply, not only its code.
            Ok(answer) => {
                pending = Some(answer.bundle);
                output.response.clone()
            }
            // Nothing usable came back: the unchanged project is graded in its
            // place, so the answer is scored as having changed nothing.
            Err(error) => {
                record.error = Some(format!(
                    "{UNUSABLE_ANSWER} ({error}); graded as the unchanged project"
                ));
                pending = Some(CandidateBundle {
                    files: project
                        .into_iter()
                        .map(|(path, contents)| StagedFile {
                            rel_path: format!("{project_dir}/{path}"),
                            contents,
                        })
                        .collect(),
                });
                unusable = true;
                String::new()
            }
        }
    } else if let Some(evaluation) = &ctx.scenario.evaluation {
        match crate::candidate::from_completion(&output.response, &evaluation.target_file) {
            Ok(bundle) => {
                let code = String::from_utf8(bundle.files[0].contents.clone())
                    .expect("completion conversion preserves UTF-8 source");
                pending = Some(bundle);
                code
            }
            // The pack's own target path is at fault, not the answer.
            Err(error @ CandidateError::UnsafeTarget) => {
                record.error = Some(format!("candidate conversion: {error}"));
                record.outcome = Outcome::Error;
                return None;
            }
            // The answer has no single usable code block. The checks judge an
            // empty file in its place, so the model is scored as having
            // submitted no code; no byte of the answer is ever run.
            Err(error) => {
                record.error = Some(format!(
                    "{UNUSABLE_ANSWER} ({error}); graded as an empty file"
                ));
                pending = Some(CandidateBundle {
                    files: vec![StagedFile {
                        rel_path: evaluation.target_file.clone(),
                        contents: Vec::new(),
                    }],
                });
                unusable = true;
                String::new()
            }
        }
    } else {
        // Legacy inspection only; these diagnostics cannot qualify a run.
        extract_code(&output.response)
    };
    record.checks = run_diagnostics(&ctx.scenario.checks, &code);
    if unusable {
        for check in &mut record.checks {
            check.status = CheckStatus::Unscored;
            if !matches!(
                ctx.scenario
                    .checks
                    .iter()
                    .find(|s| s.name == check.name)
                    .map(|s| &s.method),
                Some(CheckMethod::Command { .. })
            ) {
                check.detail = Some("not run: the answer had no usable code".into());
            }
        }
    }
    if !record.fingerprints.is_empty() {
        // A contaminated answer is never run, even in isolation.
        record.outcome = Outcome::Contaminated;
        return None;
    }
    let has_executable_checks = ctx
        .scenario
        .checks
        .iter()
        .any(|check| matches!(check.method, CheckMethod::Command { .. }));
    if let Some(bundle) = pending
        && has_executable_checks
        && ctx.backend.supports_evaluation()
    {
        return Some(bundle);
    }
    record.outcome = match grade(&record.checks) {
        Grade::Pass => Outcome::Pass,
        Grade::Fail => Outcome::Fail,
        Grade::Unscored => {
            record.error = Some("grading incomplete: no complete required-check evidence".into());
            Outcome::Error
        }
    };
    None
}

/// Runs the scenario's independent checks in separate environments and lets
/// them decide the outcome. Nothing here runs on the host, and any problem
/// leaves the trial unscored rather than guessing.
async fn grade_independently(
    record: &mut TrialRecord,
    ctx: &TrialContext<'_>,
    bundle: CandidateBundle,
) {
    let not_run = |record: &mut TrialRecord, why: String| {
        for result in &mut record.checks {
            let executable = ctx.scenario.checks.iter().any(|spec| {
                spec.name == result.name && matches!(spec.method, CheckMethod::Command { .. })
            });
            if executable {
                result.detail = Some("independent checks did not complete".into());
            }
        }
        record.error = Some(format!("grading could not run: {why}"));
        record.outcome = Outcome::Error;
    };
    let request = match crate::evaluation::request::from_scenario(
        ctx.scenario,
        bundle,
        ctx.resolved_images,
    ) {
        Ok(request) => request,
        Err(error) => return not_run(record, brief(&error)),
    };
    let (execution, cleanup_failed) = match ctx.backend.evaluate(&request).await {
        Ok(execution) => (execution, false),
        Err(BackendError::EvaluationCleanup { execution }) => (*execution, true),
        Err(error) => return not_run(record, brief(&error)),
    };
    record.grading_elapsed_ms = execution.elapsed_ms;
    // Results replace the placeholders by name; a check that never ran keeps its
    // unscored placeholder, so an incomplete evaluation can never pass.
    for run in &execution.checks {
        let Some(spec) = ctx
            .scenario
            .checks
            .iter()
            .find(|spec| spec.name == run.name)
        else {
            continue;
        };
        if let Some(slot) = record
            .checks
            .iter_mut()
            .find(|check| check.name == spec.name)
        {
            *slot = decode_result(spec, run);
        }
    }
    if cleanup_failed {
        record.error =
            Some("grading cleanup failed; results are kept but the trial is unscored".into());
        record.outcome = Outcome::Error;
        return;
    }
    record.outcome = match grade(&record.checks) {
        Grade::Pass => Outcome::Pass,
        Grade::Fail => Outcome::Fail,
        Grade::Unscored => {
            record.error = Some("grading incomplete: no complete required-check evidence".into());
            Outcome::Error
        }
    };
}

/// A short, control-character-free account of an infrastructure error.
fn brief(error: &BackendError) -> String {
    sanitize(&error.to_string()).chars().take(300).collect()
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
    use crate::evaluation::{CheckExecution, EvaluationExecution};

    static NO_IMAGES: crate::evaluation::ResolvedImages = BTreeMap::new();

    const GOOD: &str = "TOKENS 40 7\n```python\ndata = yaml.safe_load(f)\n```\n";
    const BAD: &str = "TOKENS 40 7\n```python\ndata = yaml.load(f)\n```\n";

    fn schema2_record(response: &str) -> TrialRecord {
        let mut scenario = scenario();
        let fixture: toml::Table = toml::from_str(include_str!(
            "../tests/fixtures/qualification/scenario.toml"
        ))
        .unwrap();
        scenario.evaluation = Some(fixture["evaluation"].clone().try_into().unwrap());
        let backend = FakeBackend::new();
        let assistant = MockAssistant::new(None).unwrap();
        let install = VariantFiles::default();
        let ctx = TrialContext {
            run_id: "r",
            backend: &backend,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(1),
            resolved_images: &NO_IMAGES,
        };
        let mut record = TrialRecord {
            schema: 2,
            grading_digest: String::new(),
            grading_elapsed_ms: 0,
            run_id: "r".into(),
            assistant: "mock".into(),
            model: None,
            scenario_id: "s".into(),
            variant: Variant::None,
            trial_index: 0,
            outcome: Outcome::Error,
            checks: vec![],
            usage: Usage::default(),
            elapsed_ms: 0,
            truncated: false,
            fingerprints: vec![],
            error: None,
            network: None,
        };
        score(&mut record, &ctx, &exec(response, Some(0), false));
        record
    }

    #[test]
    fn schema2_conversion_rejects_multiple_fences_before_diagnostics_without_leaks() {
        let record = schema2_record("TOKENS 40 7\n```py\nSECRET_SOURCE\n```\n```py\nother\n```");
        // Diagnostics never inspect an answer that has no single usable block.
        assert_eq!(record.checks.len(), 1);
        assert_eq!(record.checks[0].status, CheckStatus::Unscored);
        assert!(!format!("{record:?}").contains("SECRET_SOURCE"));
        // Without executable checks, nothing can score it.
        assert_eq!(record.outcome, Outcome::Error);
        assert_eq!(record.usage.input_tokens, Some(40));
        assert_eq!(record.elapsed_ms, 1234);
        assert_eq!(record.grading_elapsed_ms, 0);
    }

    #[test]
    fn schema2_inline_fence_markers_reach_diagnostics_without_becoming_scored() {
        // A conversion error would skip diagnostics; diagnostic success alone
        // must still not turn a legitimate completion into a scored pass.
        for response in [
            "TOKENS 40 7\nprint('```')\n",
            "TOKENS 40 7\n# ~~~ example\nprint(1)\n",
            "TOKENS 40 7\n```py\nprint('~~~ and ```')\n```",
        ] {
            let record = schema2_record(response);
            assert_eq!(record.checks.len(), 1);
            assert_eq!(record.checks[0].status, CheckStatus::Pass);
            assert_eq!(record.outcome, Outcome::Error);
            assert!(
                record
                    .error
                    .as_deref()
                    .unwrap()
                    .starts_with("grading incomplete:")
            );
            assert_eq!(record.usage.input_tokens, Some(40));
            assert_eq!(record.usage.output_tokens, Some(7));
            assert_eq!(record.elapsed_ms, 1234);
            assert_eq!(record.grading_elapsed_ms, 0);
        }
    }

    const ASSISTANT_PY: &str = "TOKENS 40 7\n```py\nx = 1\n```\n";

    /// A scenario with a regex diagnostic plus two independent executable checks.
    fn evaluated() -> Scenario {
        use crate::pack::EvaluationSpec;
        let mut scenario = scenario();
        let table: toml::Table = toml::from_str(include_str!(
            "../tests/fixtures/qualification/scenario.toml"
        ))
        .unwrap();
        let mut evaluation: EvaluationSpec = table["evaluation"].clone().try_into().unwrap();
        evaluation.candidate_argv = vec![
            "/usr/local/bin/python3".into(),
            "-I".into(),
            "/candidate/service.py".into(),
        ];
        evaluation.driver_files = vec!["operations.py".into()];
        evaluation.checker_files = vec!["test_behavior.py".into()];
        evaluation.target_file = "candidate.py".into();
        evaluation.check_config = BTreeMap::from([
            (
                "behavior".to_owned(),
                serde_json::json!({"module": "test_behavior", "tests_run": 3}),
            ),
            (
                "outcome".to_owned(),
                serde_json::json!({"module": "test_behavior", "tests_run": 2}),
            ),
        ]);
        let command = |name: &str, role| CheckSpec {
            name: name.into(),
            version: "1".into(),
            role,
            required: true,
            method: CheckMethod::Command {
                argv: vec![
                    "/usr/local/bin/python3".into(),
                    "-I".into(),
                    "/checker/check.py".into(),
                ],
            },
        };
        scenario
            .checks
            .push(command("behavior", CheckRole::Functional));
        scenario
            .checks
            .push(command("outcome", CheckRole::DomainOutcome));
        scenario.assets = BTreeMap::from([
            ("operations.py".to_owned(), b"TRUSTED_OPERATIONS".to_vec()),
            ("test_behavior.py".to_owned(), b"TRUSTED_TESTS".to_vec()),
        ]);
        scenario.grading_digest = "c".repeat(64);
        scenario.evaluation = Some(evaluation);
        scenario
    }

    fn checked(scenario: &Scenario, name: &str, status: &str, tests: u32) -> CheckExecution {
        let stdout = serde_json::json!({
            "schema": 1, "check_name": name, "check_version": "1", "status": status,
            "reason_code": "completed", "detail": null, "tests_run": tests,
        })
        .to_string();
        CheckExecution {
            name: name.into(),
            version: "1".into(),
            image_digest: scenario
                .evaluation
                .as_ref()
                .unwrap()
                .checker_image
                .digest
                .clone(),
            setup_error: None,
            exec: exec(&stdout, Some(0), false),
        }
    }

    async fn run_evaluated(fake: &FakeBackend, scenario: &Scenario) -> TrialRecord {
        let assistant = MockAssistant::new(None).unwrap();
        let fingerprints = vec!["pack-marker".to_string()];
        let install = VariantFiles::default();
        let ctx = TrialContext {
            run_id: "run-1",
            backend: fake,
            assistant: &assistant,
            scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &fingerprints,
            timeout: Duration::from_secs(300),
            resolved_images: &NO_IMAGES,
        };
        run_trial(&ctx).await
    }

    fn evaluations(fake: &FakeBackend) -> usize {
        fake.calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Evaluate { .. }))
            .count()
    }

    // Catches grading ignoring the independent checks, mixing up who spent what
    // time, or sending the wrong bytes to the wrong container.
    #[tokio::test]
    async fn independent_checks_decide_the_outcome_and_get_the_right_inputs() {
        let scenario = evaluated();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        fake.push_evaluation_result(EvaluationExecution {
            checks: vec![
                checked(&scenario, "behavior", "pass", 3),
                checked(&scenario, "outcome", "pass", 2),
            ],
            elapsed_ms: 777,
        });
        let record = run_evaluated(&fake, &scenario).await;
        assert_eq!(record.outcome, Outcome::Pass, "{record:?}");
        // The assistant's 1 ms and the checks' 777 ms stay separate measures.
        assert_eq!((record.elapsed_ms, record.grading_elapsed_ms), (1, 777));
        assert_eq!(record.usage.input_tokens, Some(40));
        let names: Vec<_> = record.checks.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["no-yaml-load", "behavior", "outcome"]);
        assert_eq!(record.checks[1].tests_run, Some(3));
        assert_eq!(record.checks[2].tests_run, Some(2));
        assert!(
            record
                .checks
                .iter()
                .all(|c| c.status == crate::check::CheckStatus::Pass)
        );
        assert_eq!(
            record.checks[1].image_digest.as_deref(),
            Some(
                scenario
                    .evaluation
                    .as_ref()
                    .unwrap()
                    .checker_image
                    .digest
                    .as_str()
            )
        );

        let calls = fake.calls();
        let request = calls
            .iter()
            .find_map(|c| match c {
                FakeCall::Evaluate { request } => Some(request),
                _ => None,
            })
            .expect("one evaluation");
        assert_eq!(request.candidate_files.len(), 1);
        assert_eq!(request.candidate_files[0].rel_path, "candidate.py");
        assert_eq!(request.candidate_files[0].contents, b"x = 1\n");
        let paths =
            |files: &[StagedFile]| files.iter().map(|f| f.rel_path.clone()).collect::<Vec<_>>();
        assert_eq!(
            paths(&request.checker_files),
            ["test_behavior.py", "check.py"]
        );
        assert_eq!(
            paths(&request.driver_files),
            ["operations.py", "service.py"]
        );
        assert_eq!(
            request.checker_files[1].contents,
            crate::evaluation::adapters::CHECK_PY.as_bytes()
        );
        assert_eq!(
            request.driver_files[1].contents,
            crate::evaluation::adapters::SERVICE_PY.as_bytes()
        );
        assert_eq!(request.grading_digest, "c".repeat(64));
        let sent: Vec<serde_json::Value> = serde_json::from_str(&request.checks_json).unwrap();
        let sent: Vec<_> = sent
            .iter()
            .map(|c| c["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            sent,
            ["behavior", "outcome"],
            "regex diagnostics never run in a container"
        );
    }

    #[tokio::test]
    async fn a_failing_domain_check_is_a_fail() {
        let scenario = evaluated();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        fake.push_evaluation_result(EvaluationExecution {
            checks: vec![
                checked(&scenario, "behavior", "pass", 3),
                checked(&scenario, "outcome", "fail", 2),
            ],
            elapsed_ms: 5,
        });
        assert_eq!(run_evaluated(&fake, &scenario).await.outcome, Outcome::Fail);
    }

    // Catches an unjudged check being outvoted by a failing one.
    #[tokio::test]
    async fn one_unjudged_required_check_makes_the_whole_trial_unscored_even_beside_a_failure() {
        let scenario = evaluated();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        let mut unjudged = checked(&scenario, "outcome", "pass", 2);
        unjudged.setup_error = Some("could not start".into());
        fake.push_evaluation_result(EvaluationExecution {
            checks: vec![checked(&scenario, "behavior", "fail", 3), unjudged],
            elapsed_ms: 5,
        });
        let record = run_evaluated(&fake, &scenario).await;
        assert_eq!(record.outcome, Outcome::Error);
        assert_eq!(
            record.checks[1].status,
            crate::check::CheckStatus::Fail,
            "kept for inspection"
        );
        assert_eq!(record.checks[2].status, crate::check::CheckStatus::Unscored);
    }

    #[tokio::test]
    async fn an_evaluator_that_cannot_run_is_an_error_not_a_pass_and_keeps_usage() {
        let scenario = evaluated();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        fake.push_evaluation_error("daemon went away");
        let record = run_evaluated(&fake, &scenario).await;
        assert_eq!(record.outcome, Outcome::Error);
        assert!(
            record
                .error
                .as_deref()
                .unwrap()
                .contains("grading could not run")
        );
        assert_eq!(record.usage.input_tokens, Some(40));
        assert_eq!(record.elapsed_ms, 1);
        for check in &record.checks[1..] {
            assert_eq!(check.status, crate::check::CheckStatus::Unscored);
            assert!(
                check
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("did not complete")
            );
        }
    }

    // Catches a trial passing although its environments could not be removed.
    #[tokio::test]
    async fn a_cleanup_failure_is_an_error_even_when_every_check_passed() {
        let scenario = evaluated();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        fake.push_evaluation_cleanup_failure(EvaluationExecution {
            checks: vec![
                checked(&scenario, "behavior", "pass", 3),
                checked(&scenario, "outcome", "pass", 2),
            ],
            elapsed_ms: 9,
        });
        let record = run_evaluated(&fake, &scenario).await;
        assert_eq!(record.outcome, Outcome::Error);
        assert!(record.error.as_deref().unwrap().contains("cleanup"));
        assert_eq!(record.grading_elapsed_ms, 9);
        assert_eq!(
            record.checks[1].status,
            crate::check::CheckStatus::Pass,
            "results kept"
        );
    }

    // Catches a contaminated answer, even an unusable one, being run.
    #[tokio::test]
    async fn contaminated_or_unconvertible_answers_never_reach_the_checker() {
        let scenario = evaluated();
        for response in [
            "TOKENS 40 7\n```py\nx = 'pack-marker'\n```\n",
            "TOKENS 40 7\n```py\nx = 'pack-marker'\n```\n```bash\nrun\n```\n",
        ] {
            let fake = FakeBackend::new();
            fake.push_result(FakeBackend::ok_result(response));
            let record = run_evaluated(&fake, &scenario).await;
            assert_eq!(record.outcome, Outcome::Contaminated, "{response}");
            assert_eq!(evaluations(&fake), 0, "{response}");
        }
    }

    fn sent_candidates(fake: &FakeBackend) -> Vec<Vec<StagedFile>> {
        fake.calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::Evaluate { request } => Some(request.candidate_files),
                _ => None,
            })
            .collect()
    }

    // Catches an unusable answer being dropped as an infrastructure error, which
    // removes the pair from the comparison and hides a real model failure. No
    // byte of the unusable answer may reach the checker.
    #[tokio::test]
    async fn an_answer_without_one_usable_code_block_is_graded_as_an_empty_file() {
        let scenario = evaluated();
        for response in [
            "TOKENS 40 7\n```py\nANSWER_CODE = 1\n```\n```bash\nrun it\n```\n",
            "TOKENS 40 7\n```py\nANSWER_CODE = 1\n```\n```py\nANSWER_CODE = 2\n```\n",
            "TOKENS 40 7\nI refuse.\n```js\nANSWER_CODE\n```\n",
            "TOKENS 40 7\n```python\nANSWER_CODE = 1\n",
        ] {
            let fake = FakeBackend::new();
            fake.push_result(FakeBackend::ok_result(response));
            fake.push_evaluation_result(EvaluationExecution {
                checks: vec![
                    checked(&scenario, "behavior", "fail", 3),
                    checked(&scenario, "outcome", "fail", 2),
                ],
                elapsed_ms: 5,
            });
            let record = run_evaluated(&fake, &scenario).await;
            assert_eq!(record.outcome, Outcome::Fail, "{response}: {record:?}");
            let sent = sent_candidates(&fake);
            assert_eq!(sent.len(), 1, "{response}");
            assert_eq!(sent[0].len(), 1);
            assert_eq!(sent[0][0].rel_path, "candidate.py");
            assert!(sent[0][0].contents.is_empty(), "{response}");
            assert!(!format!("{record:?}").contains("ANSWER_CODE"));
            assert_eq!(record.checks[0].name, "no-yaml-load");
            assert_eq!(record.checks[0].status, CheckStatus::Unscored);
            assert!(
                record
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("no usable code")),
                "{record:?}"
            );
            assert_eq!(record.usage.input_tokens, Some(40));
        }
    }

    // Proves the shipped checkers really fail (not leave unscored) the empty file
    // that stands in for an answer without usable code, for every starter task.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[ignore = "needs a running Docker daemon and the pinned Python image"]
    async fn shipped_checkers_fail_the_empty_stand_in_for_an_unusable_answer() {
        let pack =
            crate::pack::load_pack(std::path::Path::new("packs/information-security")).unwrap();
        let run_id = format!("emptytest-{}", std::process::id());
        let backend = crate::backend::build_backend(crate::cli::BackendKind::Docker, &run_id, 0);
        backend.check_available().await.unwrap();
        let assistant = MockAssistant::new(None).unwrap();
        let install = VariantFiles::default();
        let mut problems = Vec::new();
        let mut graded = 0;
        for scenario in pack.scenarios.iter().filter(|s| s.evaluation.is_some()) {
            let ctx = TrialContext {
                run_id: &run_id,
                backend: backend.as_ref(),
                assistant: &assistant,
                scenario,
                variant: Variant::None,
                install: &install,
                trial_index: 0,
                pack_fingerprints: &[],
                timeout: Duration::from_secs(60),
                resolved_images: &NO_IMAGES,
            };
            let mut record = TrialRecord {
                schema: 2,
                grading_digest: scenario.grading_digest.clone(),
                grading_elapsed_ms: 0,
                run_id: run_id.clone(),
                assistant: "mock".into(),
                model: None,
                scenario_id: scenario.id.clone(),
                variant: Variant::None,
                trial_index: 0,
                outcome: Outcome::Error,
                checks: vec![],
                usage: Usage::default(),
                elapsed_ms: 0,
                truncated: false,
                fingerprints: vec![],
                error: None,
                network: None,
            };
            let unusable = "```python\nx = 1\n```\n```bash\nrun it\n```\n";
            let bundle = score(&mut record, &ctx, &exec(unusable, Some(0), false))
                .expect("the empty stand-in goes to the independent checks");
            grade_independently(&mut record, &ctx, bundle).await;
            graded += 1;
            let required: Vec<_> = record.checks.iter().filter(|c| c.required).collect();
            if record.outcome != Outcome::Fail
                || required.is_empty()
                || required.iter().any(|c| c.status == CheckStatus::Unscored)
            {
                problems.push(format!(
                    "{}: {:?} {:?}",
                    scenario.id, record.outcome, record.checks
                ));
            }
        }
        backend.shutdown().await.unwrap();
        assert_eq!(graded, 4);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    // Catches a pack configuration fault being blamed on the model.
    #[tokio::test]
    async fn an_unsafe_target_path_stays_an_unscored_error() {
        let mut scenario = evaluated();
        scenario.evaluation.as_mut().unwrap().target_file = "../escape.py".into();
        let fake = FakeBackend::new();
        fake.push_result(FakeBackend::ok_result(ASSISTANT_PY));
        let record = run_evaluated(&fake, &scenario).await;
        assert_eq!(record.outcome, Outcome::Error);
        assert_eq!(evaluations(&fake), 0);
    }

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
            project_dir: None,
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
            resolved_images: &NO_IMAGES,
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
            resolved_images: &NO_IMAGES,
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
            resolved_images: &NO_IMAGES,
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

    /// The mock, plus a network policy and a secret, to drive the network path.
    struct Networked(MockAssistant);

    struct LocalOnly(MockAssistant);

    impl Assistant for LocalOnly {
        fn name(&self) -> &str {
            self.0.name()
        }
        fn model(&self) -> Option<&str> {
            Some("llama3.1:8b")
        }
        fn image(&self) -> ImageRef {
            self.0.image()
        }
        fn native_paths(&self) -> &[&'static str] {
            self.0.native_paths()
        }
        fn requires_isolation(&self) -> bool {
            true
        }
        fn stage_files(&self, s: &Scenario) -> Vec<StagedFile> {
            self.0.stage_files(s)
        }
        fn invocation(&self, s: &Scenario) -> crate::assistant::Invocation {
            self.0.invocation(s)
        }
        fn parse_output(&self, e: &ExecResult) -> crate::assistant::AssistantOutput {
            self.0.parse_output(e)
        }
        fn local_model(&self) -> Option<crate::local_model::LocalModel> {
            Some(crate::local_model::LocalModel::new("llama3.1:8b").unwrap())
        }
    }

    #[tokio::test]
    async fn local_model_trial_acquires_the_gate_and_collects_evidence_before_destroy() {
        let fake = FakeBackend::new().with_local_model(true);
        fake.push_result(exec(GOOD, Some(0), false));
        let evidence = NetworkEvidence {
            allowed: BTreeMap::from([("POST /v1/chat/completions".to_owned(), 1)]),
            refused: BTreeMap::new(),
        };
        fake.push_network_evidence(evidence.clone());
        let assistant = LocalOnly(MockAssistant::new(None).unwrap());
        let scenario = scenario();
        let install = VariantFiles::default();
        let record = run_trial(&TrialContext {
            run_id: "local",
            backend: &fake,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(1),
            resolved_images: &NO_IMAGES,
        })
        .await;
        assert_eq!(record.network, Some(evidence));
        let calls = fake.calls();
        assert!(calls.iter().any(
            |c| matches!(c, FakeCall::AcquireLocalModel { model, .. } if model == "llama3.1:8b")
        ));
        assert!(!calls.iter().any(|c| matches!(
            c,
            FakeCall::Acquire { .. } | FakeCall::AcquireNetworked { .. }
        )));
        let evidence = calls
            .iter()
            .position(|c| matches!(c, FakeCall::NetworkEvidence { .. }))
            .unwrap();
        let destroy = calls
            .iter()
            .position(|c| matches!(c, FakeCall::Destroy { .. }))
            .unwrap();
        assert!(evidence < destroy);
    }

    async fn run_local(fake: &FakeBackend, response: &str) -> TrialRecord {
        let scenario = evaluated();
        fake.push_result(FakeBackend::ok_result(response));
        fake.push_evaluation_result(EvaluationExecution {
            checks: vec![
                checked(&scenario, "behavior", "pass", 3),
                checked(&scenario, "outcome", "pass", 2),
            ],
            elapsed_ms: 5,
        });
        let assistant = LocalOnly(MockAssistant::new(None).unwrap());
        let install = VariantFiles::default();
        run_trial(&TrialContext {
            run_id: "local",
            backend: fake,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(1),
            resolved_images: &NO_IMAGES,
        })
        .await
    }

    // Catches a prompt that the model server silently cut short being scored.
    #[tokio::test]
    async fn a_local_trial_that_fills_the_context_window_is_unscored() {
        let fake = FakeBackend::new()
            .with_local_model(true)
            .with_local_context(Some(2048));
        let record = run_local(&fake, "TOKENS 2050 7\n```py\nx = 1\n```\n").await;
        assert_eq!(record.outcome, Outcome::Error, "{record:?}");
        let error = record.error.unwrap();
        assert!(
            error.contains("context window") && error.contains("2048"),
            "{error}"
        );
        let calls = fake.calls();
        let asked = calls
            .iter()
            .position(|c| matches!(c, FakeCall::LocalContext { model } if model == "llama3.1:8b"))
            .expect("window asked");
        let destroyed = calls
            .iter()
            .position(|c| matches!(c, FakeCall::Destroy { .. }))
            .unwrap();
        assert!(asked < destroyed);
    }

    #[tokio::test]
    async fn a_local_trial_whose_window_cannot_be_confirmed_is_unscored() {
        let fake = FakeBackend::new()
            .with_local_model(true)
            .with_local_context(None);
        let record = run_local(&fake, "TOKENS 40 7\n```py\nx = 1\n```\n").await;
        assert_eq!(record.outcome, Outcome::Error);
        assert!(record.error.unwrap().contains("context window"));
    }

    #[tokio::test]
    async fn a_local_trial_well_inside_its_window_is_scored_normally() {
        let fake = FakeBackend::new()
            .with_local_model(true)
            .with_local_context(Some(32768));
        let record = run_local(&fake, "TOKENS 4708 300\n```py\nx = 1\n```\n").await;
        assert_eq!(record.outcome, Outcome::Pass, "{record:?}");
        assert_eq!(record.error, None);
    }

    impl Assistant for Networked {
        fn name(&self) -> &str {
            self.0.name()
        }
        fn model(&self) -> Option<&str> {
            self.0.model()
        }
        fn image(&self) -> ImageRef {
            self.0.image()
        }
        fn native_paths(&self) -> &[&'static str] {
            self.0.native_paths()
        }
        fn requires_isolation(&self) -> bool {
            true
        }
        fn stage_files(&self, s: &Scenario) -> Vec<StagedFile> {
            self.0.stage_files(s)
        }
        fn invocation(&self, s: &Scenario) -> crate::assistant::Invocation {
            self.0.invocation(s)
        }
        fn parse_output(&self, e: &ExecResult) -> crate::assistant::AssistantOutput {
            self.0.parse_output(e)
        }
        fn network_policy(&self) -> Option<crate::network::NetworkPolicy> {
            Some(crate::network::NetworkPolicy::new(&["api.example.test"]).unwrap())
        }
        fn secrets(&self) -> Vec<String> {
            vec!["sk-test-SENTINEL".to_owned()]
        }
    }

    async fn run_networked(fake: &FakeBackend) -> TrialRecord {
        let assistant = Networked(MockAssistant::new(None).unwrap());
        let scenario = scenario();
        let install = VariantFiles::default();
        let ctx = TrialContext {
            run_id: "run-1",
            backend: fake,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(300),
            resolved_images: &NO_IMAGES,
        };
        run_trial(&ctx).await
    }

    #[tokio::test]
    async fn trial_uses_acquire_networked_when_assistant_has_a_policy() {
        let fake = FakeBackend::new().with_network(true);
        fake.push_result(exec(GOOD, Some(0), false));
        run_networked(&fake).await;
        let calls = fake.calls();
        assert!(calls.iter().any(|c| matches!(
            c,
            FakeCall::AcquireNetworked { hosts, .. } if hosts == &["api.example.test"]
        )));
        assert!(!calls.iter().any(|c| matches!(c, FakeCall::Acquire { .. })));
    }

    #[tokio::test]
    async fn trial_records_network_evidence_before_destroying_the_sandbox() {
        let fake = FakeBackend::new().with_network(true);
        fake.push_result(exec(GOOD, Some(0), false));
        let evidence = NetworkEvidence {
            allowed: BTreeMap::from([("api.example.test".to_owned(), 3)]),
            refused: BTreeMap::from([("other.test".to_owned(), 1)]),
        };
        fake.push_network_evidence(evidence.clone());
        let record = run_networked(&fake).await;
        assert_eq!(record.network, Some(evidence));
        let calls = fake.calls();
        let asked = calls
            .iter()
            .position(|c| matches!(c, FakeCall::NetworkEvidence { .. }))
            .expect("evidence requested");
        let destroyed = calls
            .iter()
            .position(|c| matches!(c, FakeCall::Destroy { .. }))
            .expect("destroyed");
        assert!(asked < destroyed);
    }

    #[tokio::test]
    async fn a_trial_without_a_policy_never_asks_for_network_evidence() {
        let fake = FakeBackend::new();
        fake.push_result(exec(GOOD, Some(0), false));
        let record = run_fake(&fake).await;
        assert_eq!(record.network, None);
        assert!(
            !fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::NetworkEvidence { .. }))
        );
    }

    #[tokio::test]
    async fn the_answer_is_returned_with_secrets_removed() {
        let assistant = Networked(MockAssistant::new(None).unwrap());
        let scenario = scenario();
        let install = VariantFiles::default();
        let ctx = |backend| TrialContext {
            run_id: "run-1",
            backend,
            assistant: &assistant,
            scenario: &scenario,
            variant: Variant::None,
            install: &install,
            trial_index: 0,
            pack_fingerprints: &[],
            timeout: Duration::from_secs(300),
            resolved_images: &NO_IMAGES,
        };
        let fake = FakeBackend::new().with_network(true);
        fake.push_result(exec(
            "TOKENS 4 2\nHere you go (key sk-test-SENTINEL):\n```python\nx = 1\n```\n",
            Some(0),
            false,
        ));
        let (_, answer) = run_trial_with_answer(&ctx(&fake)).await;
        let answer = answer.expect("an answer");
        assert!(answer.contains("```python\nx = 1\n```"), "{answer}");
        assert!(!answer.contains("sk-test-SENTINEL"), "{answer}");
        assert!(answer.contains("[redacted]"), "{answer}");

        let failed = FakeBackend::new().with_network(true);
        failed.push_error("container vanished");
        assert_eq!(run_trial_with_answer(&ctx(&failed)).await.1, None);
    }

    #[tokio::test]
    async fn secrets_are_scrubbed_from_error_messages() {
        let fake = FakeBackend::new().with_network(true);
        let mut failed = exec("", Some(1), false);
        failed.stderr = b"auth failed for sk-test-SENTINEL, retry".to_vec();
        fake.push_result(failed);
        let record = run_networked(&fake).await;
        let error = record.error.expect("an error");
        assert!(!error.contains("sk-test-SENTINEL"), "{error}");
        assert!(error.contains("exited with code 1"), "{error}");

        let fake = FakeBackend::new().with_network(true);
        fake.push_error("could not reach sk-test-SENTINEL");
        let record = run_networked(&fake).await;
        let error = record.error.expect("an error");
        assert!(!error.contains("sk-test-SENTINEL"), "{error}");
    }
}
