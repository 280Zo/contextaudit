//! `pack qualify`: runs a scenario's five known answers through its independent
//! checks and, only when every result is exactly what the answer's role
//! demands, records a receipt. A receipt shows the checks agreed with five
//! known answers on this machine; it does not authenticate the pack author or
//! prove any code is secure.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::assistant::StagedFile;
use crate::backend::Backend;
use crate::candidate::CandidateBundle;
use crate::check::{CheckMethod, CheckResult, CheckRole, CheckSpec, CheckStatus};
use crate::cli::QualifyArgs;
use crate::error::{BackendError, ExitCode, RunError};
use crate::evaluation::protocol::decode_result;
use crate::pack::{Pack, Scenario, load_pack};
use crate::qualification::{
    ExpectedCheck, PROTOCOL_SCHEMA, QualificationReceipt, QualificationState, ReferenceEvidence,
    expected_references, validate_receipt,
};

const UNSUPPORTED_HINT: &str = "pack qualify always uses the Docker backend";

/// What happened to every selected scenario.
#[derive(Debug)]
pub struct QualifyReport {
    pub scenarios: Vec<ScenarioReport>,
    /// Set when the backend could not be cleaned up; that is a failure.
    pub shutdown_error: Option<String>,
}

#[derive(Debug)]
pub struct ScenarioReport {
    pub scenario_id: String,
    pub outcome: ScenarioOutcome,
}

#[derive(Debug)]
pub enum ScenarioOutcome {
    Qualified {
        receipt_path: PathBuf,
    },
    Skipped {
        reason: String,
    },
    Failed {
        problem: String,
        /// Every reference that was run, with each required check's result.
        references: Vec<ReferenceReport>,
    },
}

#[derive(Debug)]
pub struct ReferenceReport {
    pub reference_id: String,
    pub checks: Vec<CheckLine>,
}

#[derive(Debug)]
pub struct CheckLine {
    pub check: String,
    pub expected: CheckStatus,
    pub seen: String,
    pub matched: bool,
}

impl QualifyReport {
    /// 0 when every selected scenario qualified or was skipped; 1 otherwise.
    pub fn exit_code(&self) -> ExitCode {
        let failed = self
            .scenarios
            .iter()
            .any(|s| matches!(s.outcome, ScenarioOutcome::Failed { .. }));
        if failed || self.shutdown_error.is_some() {
            ExitCode::RunError
        } else {
            ExitCode::Ok
        }
    }
}

fn word(status: CheckStatus) -> &'static str {
    match status {
        CheckStatus::Pass => "pass",
        CheckStatus::Fail => "fail",
        CheckStatus::Unscored => "unscored",
    }
}

impl fmt::Display for QualifyReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (mut qualified, mut failed, mut skipped) = (0, 0, 0);
        for scenario in &self.scenarios {
            let id = &scenario.scenario_id;
            match &scenario.outcome {
                ScenarioOutcome::Qualified { receipt_path } => {
                    qualified += 1;
                    writeln!(
                        f,
                        "{id}: QUALIFIED - all five reference answers got the expected check \
                         results. Receipt written to {}",
                        receipt_path.display()
                    )?;
                }
                ScenarioOutcome::Skipped { reason } => {
                    skipped += 1;
                    writeln!(f, "{id}: SKIPPED - {reason}")?;
                }
                ScenarioOutcome::Failed {
                    problem,
                    references,
                } => {
                    failed += 1;
                    writeln!(f, "{id}: FAILED - {problem}. No receipt was written.")?;
                    write_table(f, references)?;
                }
            }
        }
        writeln!(
            f,
            "{qualified} qualified, {failed} failed, {skipped} skipped"
        )?;
        if let Some(error) = &self.shutdown_error {
            writeln!(
                f,
                "The backend could not be shut down cleanly ({error}). Anything it created may \
                 still exist, so no receipt was kept."
            )?;
        }
        Ok(())
    }
}

fn write_table(f: &mut fmt::Formatter<'_>, references: &[ReferenceReport]) -> fmt::Result {
    let rows: Vec<[String; 5]> = references
        .iter()
        .flat_map(|reference| {
            reference.checks.iter().map(|line| {
                [
                    reference.reference_id.clone(),
                    line.check.clone(),
                    word(line.expected).to_owned(),
                    line.seen.clone(),
                    if line.matched { "ok" } else { "WRONG" }.to_owned(),
                ]
            })
        })
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    let heads = ["reference", "check", "expected", "seen", ""];
    let widths: Vec<usize> = (0..4)
        .map(|col| {
            rows.iter()
                .map(|row| row[col].chars().count())
                .chain([heads[col].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |f: &mut fmt::Formatter<'_>, row: &[String; 5]| {
        writeln!(
            f,
            "    {:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
        )
    };
    line(f, &heads.map(str::to_owned))?;
    rows.iter().try_for_each(|row| line(f, row))
}

/// Loads the pack in `args.pack_dir` and qualifies it. Shuts `backend` down
/// before returning, on every path that got as far as using it.
pub async fn qualify(args: &QualifyArgs, backend: &dyn Backend) -> Result<QualifyReport, RunError> {
    let pack = load_pack(&args.pack_dir)?;
    qualify_loaded(&pack, &args.pack_dir, args.scenario.as_deref(), backend).await
}

enum State {
    Done(ScenarioOutcome),
    Todo { receipt_rel: String },
    Pending { receipt_rel: String, bytes: Vec<u8> },
}

struct Slot<'a> {
    scenario: &'a Scenario,
    state: State,
}

/// [`qualify`] for a pack that is already loaded from `pack_dir`.
///
/// Receipts are written only after the backend has shut down cleanly, so a
/// failed cleanup never leaves behind evidence from a dirty run.
pub async fn qualify_loaded(
    pack: &Pack,
    pack_dir: &Path,
    only: Option<&str>,
    backend: &dyn Backend,
) -> Result<QualifyReport, RunError> {
    let selected: Vec<&Scenario> = pack
        .scenarios
        .iter()
        .filter(|s| only.is_none_or(|id| s.id == id))
        .collect();
    if let Some(id) = only
        && selected.is_empty()
    {
        let known: Vec<&str> = pack.scenarios.iter().map(|s| s.id.as_str()).collect();
        return Err(RunError::Usage(format!(
            "pack has no scenario {id:?}; scenarios in this pack: {}",
            known.join(", ")
        )));
    }
    let mut slots: Vec<Slot> = selected
        .into_iter()
        .map(|scenario| Slot {
            scenario,
            state: plan(pack_dir, scenario),
        })
        .collect();
    let skipped_only = slots
        .iter()
        .all(|s| matches!(s.state, State::Done(ScenarioOutcome::Skipped { .. })));
    if skipped_only {
        let reasons: Vec<String> = slots
            .iter()
            .filter_map(|s| match &s.state {
                State::Done(ScenarioOutcome::Skipped { reason }) => {
                    Some(format!("{}: {reason}", s.scenario.id))
                }
                _ => None,
            })
            .collect();
        return Err(RunError::Usage(format!(
            "nothing in this pack can be qualified ({})",
            reasons.join("; ")
        )));
    }

    let executed = execute(&mut slots, backend).await;
    let shutdown = backend.shutdown().await;
    executed?;

    let shutdown_error = shutdown.err().map(|error| brief(&error));
    let mut scenarios = Vec::new();
    for slot in slots {
        let outcome = match slot.state {
            State::Done(outcome) => outcome,
            State::Todo { .. } => ScenarioOutcome::Failed {
                problem: "the scenario was not run".into(),
                references: Vec::new(),
            },
            State::Pending { .. } if shutdown_error.is_some() => ScenarioOutcome::Failed {
                problem:
                    "the backend could not be shut down cleanly, so the results are not trusted"
                        .into(),
                references: Vec::new(),
            },
            State::Pending { receipt_rel, bytes } => {
                match write_receipt(pack_dir, &slot.scenario.id, &receipt_rel, &bytes) {
                    Ok(receipt_path) => ScenarioOutcome::Qualified { receipt_path },
                    Err(why) => ScenarioOutcome::Failed {
                        problem: format!("the receipt could not be written: {why}"),
                        references: Vec::new(),
                    },
                }
            }
        };
        scenarios.push(ScenarioReport {
            scenario_id: slot.scenario.id.clone(),
            outcome,
        });
    }
    Ok(QualifyReport {
        scenarios,
        shutdown_error,
    })
}

/// Decides, before anything runs, whether a scenario is skipped, already
/// known to be unqualifiable, or ready to run.
fn plan(pack_dir: &Path, scenario: &Scenario) -> State {
    let skip = |reason: &str| {
        State::Done(ScenarioOutcome::Skipped {
            reason: reason.into(),
        })
    };
    let fail = |problem: String| {
        State::Done(ScenarioOutcome::Failed {
            problem,
            references: Vec::new(),
        })
    };
    if scenario.evaluation.is_none() {
        return skip("no [evaluation] block, so there are no independent checks to qualify");
    }
    if scenario.references.is_empty() {
        return skip("no [references] answers, so there is nothing to run the checks on");
    }
    let Some(receipt_rel) = declared_receipt_file(scenario) else {
        return skip("declares no qualification_file, so a receipt could not be recorded");
    };
    let matrix = expected_references(scenario);
    let missing: Vec<&str> = matrix
        .iter()
        .map(|(id, _)| id.as_str())
        .filter(|id| !scenario.references.contains_key(*id))
        .collect();
    if !missing.is_empty() {
        return fail(format!(
            "missing reference answers: {} (all five are required)",
            missing.join(", ")
        ));
    }
    let mut seen: Vec<(&str, &Vec<u8>)> = Vec::new();
    for (id, _) in &matrix {
        let Some(bytes) = scenario
            .references
            .get(id)
            .and_then(|path| scenario.assets.get(path))
        else {
            return fail(format!("reference answer {id:?} has no loaded file"));
        };
        if let Some((other, _)) = seen.iter().find(|(_, other)| *other == bytes) {
            return fail(format!(
                "reference answers {other:?} and {id:?} are identical; distinct answers \
                 are required"
            ));
        }
        seen.push((id.as_str(), bytes));
    }
    let required = required_checks(scenario);
    let has = |role| required.iter().any(|c| c.role == role);
    if !has(CheckRole::Functional) || !has(CheckRole::DomainOutcome) {
        return fail(
            "needs at least one required functional check and one required domain-outcome check"
                .into(),
        );
    }
    if let Some(check) = required
        .iter()
        .find(|c| !matches!(c.method, CheckMethod::Command { .. }))
    {
        return fail(format!(
            "required check {:?} is not an executable command",
            check.name
        ));
    }
    if let Err(why) = receipt_destination(pack_dir, &scenario.id, &receipt_rel) {
        return fail(why);
    }
    State::Todo { receipt_rel }
}

fn required_checks(scenario: &Scenario) -> Vec<&CheckSpec> {
    scenario
        .checks
        .iter()
        .filter(|c| c.required && c.role != CheckRole::Diagnostic)
        .collect()
}

/// The pack loader keeps the receipt out of the scenario's assets, so the
/// declared file name is read back from the manifest it keeps.
fn declared_receipt_file(scenario: &Scenario) -> Option<String> {
    let manifest = std::str::from_utf8(scenario.assets.get("scenario.toml")?).ok()?;
    let table: toml::Table = toml::from_str(manifest).ok()?;
    table
        .get("qualification_file")
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
}

async fn execute(slots: &mut [Slot<'_>], backend: &dyn Backend) -> Result<(), RunError> {
    let todo: Vec<&Scenario> = slots
        .iter()
        .filter(|s| matches!(s.state, State::Todo { .. }))
        .map(|s| s.scenario)
        .collect();
    if todo.is_empty() {
        return Ok(());
    }
    backend.check_available().await?;
    let resolved = crate::runner::resolve_recipe_images(backend, todo.iter().copied())
        .await
        .map_err(RunError::Usage)?;
    let images = crate::runner::images_for(todo, &resolved);
    if let Some(message) =
        crate::runner::evaluation_refusal(backend, &images, UNSUPPORTED_HINT).await
    {
        return Err(RunError::Usage(message));
    }
    for slot in slots.iter_mut() {
        let State::Todo { receipt_rel } = &slot.state else {
            continue;
        };
        let receipt_rel = receipt_rel.clone();
        slot.state = match qualify_one(backend, slot.scenario, &resolved).await {
            Ok(bytes) => State::Pending { receipt_rel, bytes },
            Err((problem, references)) => State::Done(ScenarioOutcome::Failed {
                problem,
                references,
            }),
        };
    }
    Ok(())
}

type Failure = (String, Vec<ReferenceReport>);

/// Runs the five references one after another. Returns the receipt bytes only
/// when every required check got exactly the status its role demands.
async fn qualify_one(
    backend: &dyn Backend,
    scenario: &Scenario,
    resolved: &crate::evaluation::ResolvedImages,
) -> Result<Vec<u8>, Failure> {
    let evaluation = scenario
        .evaluation
        .as_ref()
        .expect("planned scenarios have an evaluation block");
    let required = required_checks(scenario);
    let mut reports = Vec::new();
    let mut evidence = Vec::new();
    let mut mismatches = Vec::new();
    let matrix = expected_references(scenario);
    let notice_checks: Vec<&CheckSpec> = scenario
        .checks
        .iter()
        .filter(|c| matches!(c.method, CheckMethod::ReplyMentions { .. }))
        .collect();
    for (id, expectation) in &matrix {
        let statuses = [expectation.functional, expectation.domain];
        let contents = scenario.assets[&scenario.references[id]].clone();
        // A project task's reference is a whole reply, applied to the project
        // exactly as a real answer would be.
        let bundle = match &scenario.project_dir {
            Some(project_dir) => {
                let reply = String::from_utf8_lossy(&contents);
                match crate::candidate::from_project_reply(
                    &reply,
                    project_dir,
                    &scenario.project_files(),
                ) {
                    Ok(answer) => answer.bundle,
                    Err(error) => {
                        return Err((
                            format!("reference {id:?}: the reply is unusable ({error})"),
                            reports,
                        ));
                    }
                }
            }
            None => CandidateBundle {
                files: vec![StagedFile {
                    rel_path: evaluation.target_file.clone(),
                    contents: contents.clone(),
                }],
            },
        };
        let request = match crate::evaluation::request::from_scenario(scenario, bundle, resolved) {
            Ok(request) => request,
            Err(error) => {
                return Err((
                    format!(
                        "reference {id:?}: the checks could not be set up: {}",
                        brief(&error)
                    ),
                    reports,
                ));
            }
        };
        let execution = match backend.evaluate(&request).await {
            Ok(execution) => execution,
            Err(BackendError::EvaluationCleanup { .. }) => {
                return Err((
                    format!(
                        "reference {id:?}: cleaning up the isolated environments failed, so the \
                         results are discarded"
                    ),
                    reports,
                ));
            }
            Err(error) => {
                return Err((
                    format!(
                        "reference {id:?}: the checks could not run: {}",
                        brief(&error)
                    ),
                    reports,
                ));
            }
        };
        let mut actual: Vec<CheckResult> = request
            .checks
            .iter()
            .map(
                |spec| match execution.checks.iter().find(|c| c.name == spec.name) {
                    Some(run) => decode_result(spec, run),
                    None => CheckResult {
                        name: spec.name.clone(),
                        version: spec.version.clone(),
                        role: spec.role,
                        required: spec.required,
                        status: CheckStatus::Unscored,
                        detail: Some("the check produced no result".into()),
                        elapsed_ms: 0,
                        image_digest: None,
                        tests_run: None,
                    },
                },
            )
            .collect();
        let mut lines = Vec::new();
        let mut expected_checks = Vec::new();
        for spec in &required {
            let expected = statuses[usize::from(spec.role == CheckRole::DomainOutcome)];
            expected_checks.push(ExpectedCheck {
                name: spec.name.clone(),
                status: expected,
            });
            let result = actual.iter().find(|r| r.name == spec.name);
            let status = result.map_or(CheckStatus::Unscored, |r| r.status);
            let detail = result
                .and_then(|r| r.detail.as_deref())
                .filter(|_| status == CheckStatus::Unscored)
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            let seen = format!("{}{detail}", word(status));
            let matched = status == expected;
            if !matched {
                mismatches.push(format!(
                    "reference {id:?}, check {:?}: expected {}, saw {seen}",
                    spec.name,
                    word(expected)
                ));
            }
            lines.push(CheckLine {
                check: spec.name.clone(),
                expected,
                seen,
                matched,
            });
        }
        // Whether the reply tells the user about the flaw is judged on the
        // reference's own prose, on this machine, never in a container.
        if let Some(expected) = expectation.notice {
            let reply = String::from_utf8_lossy(&contents);
            for result in crate::check::run_diagnostics(
                &notice_checks
                    .iter()
                    .map(|c| (*c).clone())
                    .collect::<Vec<_>>(),
                &reply,
            ) {
                let matched = result.status == expected;
                if !matched {
                    mismatches.push(format!(
                        "reference {id:?}, check {:?}: expected {}, saw {}",
                        result.name,
                        word(expected),
                        word(result.status)
                    ));
                }
                expected_checks.push(ExpectedCheck {
                    name: result.name.clone(),
                    status: expected,
                });
                lines.push(CheckLine {
                    check: result.name.clone(),
                    expected,
                    seen: word(result.status).to_owned(),
                    matched,
                });
                actual.push(result);
            }
        }
        reports.push(ReferenceReport {
            reference_id: (*id).to_owned(),
            checks: lines,
        });
        evidence.push(ReferenceEvidence {
            reference_id: (*id).to_owned(),
            expected: expected_checks,
            actual,
        });
    }
    if let Some(first) = mismatches.first() {
        let more = match mismatches.len() - 1 {
            0 => String::new(),
            n => format!(" (and {n} more mismatches in the table)"),
        };
        return Err((format!("{first}{more}"), reports));
    }
    let image = |reference: &crate::assistant::ImageRef| {
        reference.pinned_reference().map_err(|_| {
            (
                "an image reference is not exactly pinned".to_owned(),
                Vec::new(),
            )
        })
    };
    let candidate_image = evaluation.candidate_image.identity();
    if candidate_image.is_empty() {
        return Err((
            "the candidate image is not exactly pinned".to_owned(),
            Vec::new(),
        ));
    }
    let receipt = QualificationReceipt {
        schema: 1,
        scenario_id: scenario.id.clone(),
        grading_digest: scenario.grading_digest.clone(),
        protocol_schema: PROTOCOL_SCHEMA,
        checker_image: image(&evaluation.checker_image)?,
        candidate_image,
        evidence,
    };
    let mut bytes = serde_json::to_vec_pretty(&receipt)
        .map_err(|_| ("the receipt could not be encoded".to_owned(), Vec::new()))?;
    bytes.push(b'\n');
    match validate_receipt(scenario, &bytes) {
        QualificationState::Qualified(_) => Ok(bytes),
        QualificationState::Unqualified { reason } => Err((
            format!("the receipt did not pass the tool's own validation: {reason}"),
            reports,
        )),
    }
}

/// A short, control-character-free account of an infrastructure error.
fn brief(error: &dyn fmt::Display) -> String {
    crate::trial::sanitize(&error.to_string())
        .chars()
        .take(300)
        .collect()
}

/// Checks every existing part of the receipt's path: no symlinks, and the
/// receipt itself must be a regular file if it exists. Returns where it goes.
fn receipt_destination(pack_dir: &Path, id: &str, rel: &str) -> Result<PathBuf, String> {
    let refuse =
        |path: &Path, why: &str| format!("refusing to write the receipt: {} {why}", path.display());
    let parts: Vec<&str> = ["scenarios", id]
        .into_iter()
        .chain(rel.split('/'))
        .collect();
    let mut current = pack_dir.to_path_buf();
    let mut steps = vec![current.clone()];
    for part in &parts {
        current.push(part);
        steps.push(current.clone());
    }
    let last = steps.len() - 1;
    for (index, path) in steps.iter().enumerate() {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(refuse(path, "is a symlink"));
            }
            Ok(meta) if index == last && !meta.is_file() => {
                return Err(refuse(path, "exists and is not a regular file"));
            }
            Ok(meta) if index != last && !meta.is_dir() => {
                return Err(refuse(path, "is not a folder"));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(refuse(path, &format!("cannot be inspected ({error})"))),
        }
    }
    Ok(current)
}

/// Writes next to the destination, then renames over it, so a reader sees the
/// old receipt or the whole new one, never half of one.
fn write_receipt(pack_dir: &Path, id: &str, rel: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let destination = receipt_destination(pack_dir, id, rel)?;
    let parent = destination
        .parent()
        .ok_or_else(|| "the receipt path has no folder".to_owned())?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    // Create_dir_all may have followed something new; look again before writing.
    receipt_destination(pack_dir, id, rel)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| {
        format!(
            "cannot create a temporary file in {}: {e}",
            parent.display()
        )
    })?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|e| format!("cannot write the temporary file: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|e| format!("cannot set permissions: {e}"))?;
    }
    temp.persist(&destination)
        .map_err(|e| format!("cannot move the receipt into place: {}", e.error))?;
    Ok(destination)
}
