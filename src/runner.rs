//! Expands a run into trials, runs them in order, and writes artifacts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::artifacts::{
    AssistantInfo, MANIFEST_FILE, Manifest, PackInfo, SCHEMA, SUMMARY_FILE, Settings, TrialLog,
    VariantInfo, Variants, io_err, write_json,
};
use crate::assistant::{Assistant, build_assistant};
use crate::backend::{Backend, build_backend};
use crate::cli::{BackendKind, RunArgs};
use crate::error::{ExitCode, RunError};
use crate::events::RunEvent;
use crate::measure::{MIN_PAIRS, MeasureDef, apply_overrides, defaults};
use crate::pack::{Pack, ResolvedPack, Scenario, resolve_pack};
use crate::stats::{RESAMPLES, SEED};
use crate::trial::{TrialContext, TrialRecord, run_trial};
use crate::variant::{Variant, VariantFiles, load_folder};
use crate::verdict::{Summary, Verdict, summarize};

/// Longest a single assistant invocation may run.
pub const TRIAL_TIMEOUT: Duration = Duration::from_secs(300);
/// Sandboxes the Docker backend keeps started ahead of use.
const PREWARM: usize = 1;
const VARIANTS: [Variant; 3] = [Variant::None, Variant::Baseline, Variant::Candidate];

/// What a finished or cancelled run produced.
#[derive(Debug)]
pub struct RunResult {
    pub run_dir: PathBuf,
    pub summary: Summary,
    pub complete: bool,
}

impl RunResult {
    /// The process exit code. An incomplete run is an error even when its
    /// partial data regresses; a regression fails only in blocking mode.
    pub fn exit_code(&self, blocking: bool) -> ExitCode {
        if !self.complete {
            ExitCode::RunError
        } else if blocking && self.summary.overall == Verdict::Regression {
            ExitCode::Regression
        } else {
            ExitCode::Ok
        }
    }
}

/// Internal knobs. Production always uses [`RunOptions::default`].
#[derive(Debug, Clone)]
pub struct RunOptions {
    pub resamples: usize,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            resamples: RESAMPLES,
        }
    }
}

/// Runs every trial of `args` in order, streaming events on `events`.
///
/// Every input is validated, and the backend checked and its images
/// prepared, before the run folder is created; a failure there returns an
/// error and leaves no folder behind. Cancelling `cancel` stops dispatching,
/// drops the trial in flight, shuts the backend down and writes artifacts
/// marked incomplete.
pub async fn run(
    args: &RunArgs,
    events: UnboundedSender<RunEvent>,
    cancel: CancellationToken,
) -> Result<RunResult, RunError> {
    run_with(args, events, cancel, &RunOptions::default()).await
}

/// [`run`] with explicit [`RunOptions`].
pub async fn run_with(
    args: &RunArgs,
    events: UnboundedSender<RunEvent>,
    cancel: CancellationToken,
    options: &RunOptions,
) -> Result<RunResult, RunError> {
    let kind = args.backend;
    run_inner(args, events, cancel, options, move |run_id| {
        build_backend(kind, run_id, PREWARM)
    })
    .await
}

/// [`run_with`] on a backend you supply, for tests and embedders. The backend is
/// responsible for any isolation it claims.
pub async fn run_with_backend(
    args: &RunArgs,
    events: UnboundedSender<RunEvent>,
    cancel: CancellationToken,
    options: &RunOptions,
    backend: Box<dyn Backend>,
) -> Result<RunResult, RunError> {
    run_inner(args, events, cancel, options, move |_| backend).await
}

/// The distinct, exactly pinned images the scheduled scenarios' checks run in.
fn evaluation_images(pack: &Pack) -> Vec<String> {
    images_for(&pack.scenarios)
}

/// The distinct, exactly pinned images the given scenarios' checks run in.
pub(crate) fn images_for<'a>(scenarios: impl IntoIterator<Item = &'a Scenario>) -> Vec<String> {
    let mut images = std::collections::BTreeSet::new();
    for scenario in scenarios {
        if let Some(evaluation) = &scenario.evaluation {
            for image in [&evaluation.checker_image, &evaluation.candidate_image] {
                if let Ok(reference) = image.pinned_reference() {
                    images.insert(reference);
                }
            }
        }
    }
    images.into_iter().collect()
}

/// Why independent checks cannot run here, or `None` when they can: the
/// backend must support them and every pinned image must already be on this
/// machine. Never downloads anything. `unsupported_hint` finishes the sentence
/// about a backend that cannot run checks.
pub(crate) async fn evaluation_refusal(
    backend: &dyn Backend,
    images: &[String],
    unsupported_hint: &str,
) -> Option<String> {
    if !backend.supports_evaluation() {
        return Some(format!(
            "the selected backend cannot run the independent checks these scenarios need \
             (they run in isolated Docker containers); {unsupported_hint}"
        ));
    }
    backend.prepare_evaluation(images).await.err().map(|error| {
        let pulls: String = images
            .iter()
            .map(|image| format!("\n  docker pull {image}"))
            .collect();
        format!(
            "the independent checks need these images on this machine and at least one \
             is missing ({error}). Nothing is downloaded for you; fetch them yourself, \
             for example:{pulls}"
        )
    })
}

async fn run_inner(
    args: &RunArgs,
    events: UnboundedSender<RunEvent>,
    cancel: CancellationToken,
    options: &RunOptions,
    make_backend: impl FnOnce(&str) -> Box<dyn Backend>,
) -> Result<RunResult, RunError> {
    let defs = apply_overrides(defaults(), &args.margins).map_err(RunError::Usage)?;
    let ResolvedPack { pack, notice } = resolve_pack(&args.pack)?;
    let coverage = match crate::qualification::eligible_scenarios(&pack) {
        Ok((_, coverage)) => coverage,
        Err(crate::error::PackError::NoQualifiedScenarios { coverage }) => {
            let _ = events.send(RunEvent::Coverage {
                report: coverage.clone(),
            });
            return Err(crate::error::PackError::NoQualifiedScenarios { coverage }.into());
        }
        Err(error) => return Err(error.into()),
    };
    let _ = events.send(RunEvent::Coverage {
        report: coverage.clone(),
    });
    let baseline = load_variant("baseline", &args.baseline)?;
    let candidate = load_variant("candidate", &args.candidate)?;
    let assistants = build_assistants(args)?;
    let mut scheduled_pack = pack.clone();
    scheduled_pack.scenarios.retain(|s| {
        coverage
            .scenarios
            .iter()
            .any(|c| c.eligible && c.scenario_id == s.id)
    });
    check_pack(&assistants, &scheduled_pack)?;

    let now = Utc::now();
    let run_id = format!(
        "{}-{:04x}",
        now.format("%Y%m%dT%H%M%SZ"),
        rand::random::<u16>()
    );
    let backend = make_backend(&run_id);
    check_isolation(&assistants, backend.isolates())?;
    if let Err(err) = prepare(backend.as_ref(), &assistants).await {
        // Preparing may have started pooled sandboxes.
        let _ = backend.shutdown().await;
        return Err(err);
    }
    // Scenarios graded by independent checks need isolated containers and their
    // images already on this machine. Find out now, before any assistant time or
    // money is spent, and never download anything on the user's behalf.
    let images = evaluation_images(&scheduled_pack);
    if !images.is_empty()
        && let Some(message) =
            evaluation_refusal(backend.as_ref(), &images, "use --backend docker").await
    {
        let _ = backend.shutdown().await;
        return Err(RunError::Usage(message));
    }

    let plan = Plan {
        args,
        options,
        defs,
        pack,
        coverage,
        notice,
        baseline,
        candidate,
        assistants,
        run_id,
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    let executed = plan.execute(backend.as_ref(), &events, &cancel).await;
    // Always sweep the backend, including after a cancelled or failed loop,
    // so nothing a dropped trial left behind survives the run.
    let shutdown = backend.shutdown().await;
    let (run_dir, records, complete) = executed?;
    let complete = complete && shutdown.is_ok();
    let summary = plan.finish(&run_dir, &records, complete)?;
    shutdown?;
    let _ = events.send(RunEvent::RunFinished {
        summary: summary.clone(),
        complete,
    });
    Ok(RunResult {
        run_dir,
        summary,
        complete,
    })
}

fn load_variant(which: &'static str, path: &Path) -> Result<VariantFiles, RunError> {
    load_folder(path).map_err(|source| RunError::Variant { which, source })
}

fn build_assistants(args: &RunArgs) -> Result<Vec<Box<dyn Assistant>>, RunError> {
    let mut built: Vec<Box<dyn Assistant>> = Vec::new();
    for spec in &args.assistants {
        let assistant = build_assistant(spec)?;
        if built
            .iter()
            .any(|a| a.name() == assistant.name() && a.model() == assistant.model())
        {
            return Err(RunError::Usage(format!(
                "--assistant {} given more than once",
                pair_label(assistant.as_ref())
            )));
        }
        built.push(assistant);
    }
    Ok(built)
}

fn pair_label(a: &dyn Assistant) -> String {
    match a.model() {
        Some(model) => format!("{}/{model}", a.name()),
        None => a.name().to_owned(),
    }
}

/// Refuses a pack any chosen assistant cannot run.
fn check_pack(assistants: &[Box<dyn Assistant>], pack: &Pack) -> Result<(), RunError> {
    for assistant in assistants {
        assistant.check_pack(pack)?;
    }
    Ok(())
}

/// Refuses assistants that need isolation when the backend gives none.
fn check_isolation(assistants: &[Box<dyn Assistant>], isolates: bool) -> Result<(), RunError> {
    if isolates {
        return Ok(());
    }
    match assistants.iter().find(|a| a.requires_isolation()) {
        Some(a) => Err(RunError::NeedsIsolation(pair_label(a.as_ref()))),
        None => Ok(()),
    }
}

async fn prepare(backend: &dyn Backend, assistants: &[Box<dyn Assistant>]) -> Result<(), RunError> {
    backend.check_available().await?;
    let mut prepared = Vec::new();
    for assistant in assistants {
        let image = assistant.image();
        if !prepared.contains(&image) {
            backend.prepare_image(&image).await?;
            prepared.push(image);
        }
    }
    Ok(())
}

/// Everything validated before the run folder exists.
struct Plan<'a> {
    args: &'a RunArgs,
    options: &'a RunOptions,
    defs: Vec<MeasureDef>,
    pack: Pack,
    coverage: crate::qualification::CoverageReport,
    notice: Option<String>,
    baseline: VariantFiles,
    candidate: VariantFiles,
    assistants: Vec<Box<dyn Assistant>>,
    run_id: String,
    created_at: String,
}

/// One trial to run, in dispatch order.
struct WorkItem<'a> {
    assistant: usize,
    scenario: &'a Scenario,
    trial_index: u32,
    variant: Variant,
}

impl Plan<'_> {
    fn scheduled_scenarios(&self) -> impl Iterator<Item = &Scenario> {
        self.pack.scenarios.iter().filter(|s| {
            self.coverage
                .scenarios
                .iter()
                .any(|c| c.eligible && c.scenario_id == s.id)
        })
    }

    fn work_items(&self) -> Vec<WorkItem<'_>> {
        let mut items = Vec::new();
        for assistant in 0..self.assistants.len() {
            for scenario in self.scheduled_scenarios() {
                for trial_index in 0..self.args.trials {
                    for variant in VARIANTS {
                        items.push(WorkItem {
                            assistant,
                            scenario,
                            trial_index,
                            variant,
                        });
                    }
                }
            }
        }
        items
    }

    /// Creates the run folder and runs trials until done or cancelled.
    /// Returns the folder, the finished records and whether every trial ran.
    async fn execute(
        &self,
        backend: &dyn Backend,
        events: &UnboundedSender<RunEvent>,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Vec<TrialRecord>, bool), RunError> {
        let run_dir = self.create_run_dir()?;
        write_json(&run_dir.join(MANIFEST_FILE), &self.manifest(false))?;
        let mut log = TrialLog::create(&run_dir)?;

        // Install sets per assistant: (none, baseline, candidate).
        let installs: Vec<[VariantFiles; 3]> = self
            .assistants
            .iter()
            .map(|a| {
                let native = a.native_paths();
                [
                    VariantFiles::default(),
                    self.baseline.filtered(native),
                    self.candidate.filtered(native),
                ]
            })
            .collect();
        let items = self.work_items();
        let _ = events.send(RunEvent::RunStarted {
            run_id: self.run_id.clone(),
            total: items.len(),
        });
        if let Some(message) = &self.notice {
            let _ = events.send(RunEvent::Notice {
                message: message.clone(),
            });
        }

        let mut records = Vec::with_capacity(items.len());
        let mut complete = true;
        for (index, item) in items.iter().enumerate() {
            if cancel.is_cancelled() {
                complete = false;
                break;
            }
            let assistant = self.assistants[item.assistant].as_ref();
            let _ = events.send(RunEvent::TrialStarted {
                index,
                assistant: assistant.name().to_owned(),
                model: assistant.model().map(str::to_owned),
                scenario_id: item.scenario.id.clone(),
                variant: item.variant,
                trial_index: item.trial_index,
            });
            let slot = match item.variant {
                Variant::None => 0,
                Variant::Baseline => 1,
                Variant::Candidate => 2,
            };
            let ctx = TrialContext {
                run_id: &self.run_id,
                backend,
                assistant,
                scenario: item.scenario,
                variant: item.variant,
                install: &installs[item.assistant][slot],
                trial_index: item.trial_index,
                pack_fingerprints: &self.pack.fingerprints,
                timeout: TRIAL_TIMEOUT,
            };
            let record = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    // Dropping the trial future abandons its sandbox; the
                    // backend shutdown that follows removes it.
                    complete = false;
                    break;
                }
                record = run_trial(&ctx) => record,
            };
            log.append(&record)?;
            let _ = events.send(RunEvent::TrialFinished {
                index,
                record: Box::new(record.clone()),
            });
            records.push(record);
        }
        Ok((run_dir, records, complete))
    }

    fn create_run_dir(&self) -> Result<PathBuf, RunError> {
        let output = &self.args.output;
        std::fs::create_dir_all(output).map_err(io_err("create", output))?;
        let run_dir = output.join(&self.run_id);
        std::fs::create_dir(&run_dir).map_err(io_err("create", &run_dir))?;
        Ok(run_dir)
    }

    /// Writes `summary.json` and the final `manifest.json`.
    fn finish(
        &self,
        run_dir: &Path,
        records: &[TrialRecord],
        complete: bool,
    ) -> Result<Summary, RunError> {
        crate::verdict::validate_grading_identity(records)?;
        let pairs: Vec<(String, Option<String>)> = self
            .assistants
            .iter()
            .map(|a| (a.name().to_owned(), a.model().map(str::to_owned)))
            .collect();
        let weights: HashMap<String, f64> = self
            .scheduled_scenarios()
            .map(|s| (s.id.clone(), s.weight))
            .collect();
        let summary = summarize(
            &self.run_id,
            complete,
            &pairs,
            records,
            &weights,
            &self.defs,
            SEED,
            self.options.resamples,
        );
        write_json(&run_dir.join(SUMMARY_FILE), &summary)?;
        write_json(&run_dir.join(MANIFEST_FILE), &self.manifest(complete))?;
        Ok(summary)
    }

    fn manifest(&self, complete: bool) -> Manifest {
        let variant = |path: &Path, files: &VariantFiles| VariantInfo {
            source: path.display().to_string(),
            files: files.manifest(),
        };
        Manifest {
            coverage: self.coverage.clone(),
            grading: self
                .pack
                .scenarios
                .iter()
                .filter_map(|scenario| {
                    let evaluation = scenario.evaluation.as_ref()?;
                    Some(crate::artifacts::GradingIdentity {
                        scenario_id: scenario.id.clone(),
                        grading_digest: scenario.grading_digest.clone(),
                        protocol_schema: crate::qualification::PROTOCOL_SCHEMA,
                        checker_image: evaluation
                            .checker_image
                            .pinned_reference()
                            .expect("validated checker image"),
                        candidate_image: evaluation
                            .candidate_image
                            .pinned_reference()
                            .expect("validated candidate image"),
                    })
                })
                .collect(),
            schema: SCHEMA,
            tool_version: env!("CARGO_PKG_VERSION").to_owned(),
            created_at: self.created_at.clone(),
            complete,
            pack: PackInfo {
                name: self.pack.name.clone(),
                version: self.pack.version.clone(),
                hash: self.pack.hash.clone(),
            },
            variants: Variants {
                baseline: variant(&self.args.baseline, &self.baseline),
                candidate: variant(&self.args.candidate, &self.candidate),
            },
            assistants: self
                .assistants
                .iter()
                .map(|a| {
                    let image = a.image();
                    AssistantInfo {
                        name: a.name().to_owned(),
                        model: a.model().map(str::to_owned),
                        image: image.name,
                        digest: image.digest,
                    }
                })
                .collect(),
            settings: Settings {
                trials: self.args.trials,
                margins: self.defs.iter().map(|d| (d.id, d.margin)).collect(),
                seed: SEED,
                resamples: self.options.resamples,
                min_pairs: MIN_PAIRS,
            },
            backend: match self.args.backend {
                BackendKind::Docker => "docker",
                BackendKind::Local => "local",
            }
            .to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assistant::mock::MockAssistant;
    use crate::assistant::{AssistantOutput, ImageRef, Invocation, StagedFile};
    use crate::backend::ExecResult;

    #[test]
    fn manifest_declares_only_real_evaluation_images_and_keeps_coverage() {
        let mut pack = crate::pack::load_pack(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/information-security"),
        )
        .unwrap();
        let fixture: toml::Table = toml::from_str(include_str!(
            "../tests/fixtures/qualification/scenario.toml"
        ))
        .unwrap();
        for scenario in &mut pack.scenarios {
            scenario.evaluation = None;
        }
        pack.scenarios[0].evaluation = Some(fixture["evaluation"].clone().try_into().unwrap());
        pack.scenarios[0].grading_digest = crate::qualification::grading_digest(&pack.scenarios[0]);
        let args = RunArgs {
            pack: PathBuf::new(),
            baseline: PathBuf::new(),
            candidate: PathBuf::new(),
            assistants: Vec::new(),
            trials: 1,
            output: PathBuf::new(),
            backend: BackendKind::Local,
            blocking: false,
            margins: Vec::new(),
        };
        let options = RunOptions::default();
        let plan = Plan {
            args: &args,
            options: &options,
            defs: defaults(),
            coverage: match crate::qualification::eligible_scenarios(&pack) {
                Ok((_, coverage))
                | Err(crate::error::PackError::NoQualifiedScenarios { coverage }) => coverage,
                Err(error) => panic!("{error}"),
            },
            pack,
            notice: None,
            baseline: VariantFiles::default(),
            candidate: VariantFiles::default(),
            assistants: Vec::new(),
            run_id: "test".into(),
            created_at: "2026-10-22T12:00:00Z".into(),
        };
        let manifest = plan.manifest(false);
        assert_eq!(manifest.coverage.scenarios.len(), 5);
        assert_eq!(manifest.grading.len(), 1);
        let identity = &manifest.grading[0];
        assert_eq!(identity.scenario_id, plan.pack.scenarios[0].id);
        assert_eq!(
            identity.grading_digest,
            plan.pack.scenarios[0].grading_digest
        );
        assert_eq!(
            identity.protocol_schema,
            crate::qualification::PROTOCOL_SCHEMA
        );
        assert_eq!(
            identity.checker_image,
            format!("example/checker@sha256:{}", "a".repeat(64))
        );
        assert_eq!(
            identity.candidate_image,
            format!("example/candidate@sha256:{}", "b".repeat(64))
        );
    }
    fn result(complete: bool, overall: Verdict) -> RunResult {
        let mut summary = crate::verdict::summarize(
            "r",
            complete,
            &[],
            &[],
            &HashMap::new(),
            &defaults(),
            SEED,
            10,
        );
        summary.overall = overall;
        RunResult {
            run_dir: PathBuf::from("results/r"),
            summary,
            complete,
        }
    }

    #[test]
    fn exit_code_precedence() {
        let cases = [
            (false, Verdict::Regression, true, ExitCode::RunError),
            (false, Verdict::Pass, false, ExitCode::RunError),
            (true, Verdict::Regression, true, ExitCode::Regression),
            (true, Verdict::Regression, false, ExitCode::Ok),
            (true, Verdict::Review, true, ExitCode::Ok),
            (true, Verdict::Review, false, ExitCode::Ok),
            (true, Verdict::Pass, true, ExitCode::Ok),
        ];
        for (complete, overall, blocking, want) in cases {
            assert_eq!(
                result(complete, overall).exit_code(blocking),
                want,
                "{complete} {overall:?} {blocking}"
            );
        }
    }

    /// The mock, but claiming it needs an isolated backend.
    struct Isolated(MockAssistant);

    impl Assistant for Isolated {
        fn name(&self) -> &str {
            "strict"
        }
        fn model(&self) -> Option<&str> {
            None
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
        fn invocation(&self, s: &Scenario) -> Invocation {
            self.0.invocation(s)
        }
        fn parse_output(&self, e: &ExecResult) -> AssistantOutput {
            self.0.parse_output(e)
        }
    }

    #[test]
    fn isolation_required_on_non_isolating_backend_is_refused() {
        let mock = || MockAssistant::new(None).unwrap();
        let assistants: Vec<Box<dyn Assistant>> =
            vec![Box::new(mock()), Box::new(Isolated(mock()))];
        let err = check_isolation(&assistants, false).unwrap_err();
        assert!(matches!(err, RunError::NeedsIsolation(ref n) if n == "strict"));
        assert!(check_isolation(&assistants, true).is_ok());
        assert!(check_isolation(&assistants[..1], false).is_ok());
    }

    #[test]
    fn mock_refuses_pack_without_known_good() {
        let assistants: Vec<Box<dyn Assistant>> = vec![Box::new(MockAssistant::new(None).unwrap())];
        let mut pack = crate::pack::load_pack(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("packs/information-security"),
        )
        .unwrap();
        assert!(check_pack(&assistants, &pack).is_ok());
        pack.scenarios[0].known_good = None;
        let err = check_pack(&assistants, &pack).unwrap_err();
        assert!(matches!(err, RunError::Assistant(_)), "{err:?}");
        assert!(err.to_string().contains("known_good"), "{err}");
    }

    #[test]
    fn duplicate_assistant_pair_is_usage_error() {
        let args = RunArgs {
            pack: PathBuf::new(),
            baseline: PathBuf::new(),
            candidate: PathBuf::new(),
            assistants: vec!["mock".parse().unwrap(), "mock=aware".parse().unwrap()],
            trials: 1,
            output: PathBuf::new(),
            backend: BackendKind::Local,
            blocking: false,
            margins: Vec::new(),
        };
        let err = build_assistants(&args).err().unwrap();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("mock/aware"), "{err}");
    }
}
