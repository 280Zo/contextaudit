//! Expands a run into trials, runs them in order, and writes artifacts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::artifacts::{
    AssistantInfo, MANIFEST_FILE, Manifest, PackInfo, REPORT_FILE, SCHEMA, SUMMARY_FILE, Settings,
    TrialLog, VariantInfo, Variants, io_err, write_json,
};
use crate::assistant::ImageSpec;
use crate::assistant::{Assistant, build_assistant_with};
use crate::backend::{Backend, build_backend};
use crate::cli::{BackendKind, RunArgs};
use crate::error::{BackendError, ExitCode, RunError};
use crate::evaluation::ResolvedImages;
use crate::events::RunEvent;
use crate::measure::{MIN_PAIRS, MeasureDef, apply_overrides, defaults};
use crate::pack::{Pack, ResolvedPack, Scenario, resolve_pack};
use crate::stats::{RESAMPLES, SEED};
use crate::trial::{TrialContext, TrialRecord, run_trial_with_answer};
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
    /// The credential the command line already found and got approved, if the
    /// chosen assistants need one.
    pub credential: Option<crate::credentials::Credential>,
    /// Loopback endpoint override for fake-server tests; not a CLI option.
    pub ollama_addr: std::net::SocketAddr,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            resamples: RESAMPLES,
            credential: None,
            ollama_addr: std::net::SocketAddr::from(([127, 0, 0, 1], 11434)),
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
fn evaluation_images(pack: &Pack, resolved: &ResolvedImages) -> Vec<String> {
    images_for(&pack.scenarios, resolved)
}

/// The distinct, exactly pinned images the given scenarios' checks run in. A
/// recipe-pinned image counts as the exact image `resolved` holds for it.
pub(crate) fn images_for<'a>(
    scenarios: impl IntoIterator<Item = &'a Scenario>,
    resolved: &ResolvedImages,
) -> Vec<String> {
    let mut images = std::collections::BTreeSet::new();
    for scenario in scenarios {
        if let Some(evaluation) = &scenario.evaluation {
            let candidate = match &evaluation.candidate_image {
                ImageSpec::Pinned(image) => Some(image),
                spec @ ImageSpec::Recipe { .. } => resolved.get(&spec.identity()),
            };
            for image in std::iter::once(&evaluation.checker_image).chain(candidate) {
                if let Ok(reference) = image.pinned_reference() {
                    images.insert(reference);
                }
            }
        }
    }
    images.into_iter().collect()
}

/// Finds, once each, every recipe-pinned candidate image the scenarios need,
/// and checks its recipe label. Never downloads anything. The error says what
/// is wrong and to run `contextaudit setup`.
pub(crate) async fn resolve_recipe_images<'a>(
    backend: &dyn Backend,
    scenarios: impl IntoIterator<Item = &'a Scenario>,
) -> Result<ResolvedImages, String> {
    let mut resolved = ResolvedImages::new();
    // A backend that cannot run checks gets the "use --backend docker"
    // refusal from `evaluation_refusal`; setup would not help it.
    if !backend.supports_evaluation() {
        return Ok(resolved);
    }
    for scenario in scenarios {
        let Some(evaluation) = &scenario.evaluation else {
            continue;
        };
        let spec = &evaluation.candidate_image;
        let ImageSpec::Recipe { name, recipe } = spec else {
            continue;
        };
        let identity = spec.identity();
        if resolved.contains_key(&identity) {
            continue;
        }
        let image =
            backend
                .resolve_recipe_image(name, recipe)
                .await
                .map_err(|error| match error {
                    BackendError::RecipeImageMissing(_) | BackendError::RecipeMismatch { .. } => {
                        format!("the independent checks cannot run: {error}")
                    }
                    other => format!(
                        "the independent checks cannot run: image {name:?} could not be checked \
                     against its recipe ({other}). Run `contextaudit setup` to build it; \
                     nothing is downloaded for you"
                    ),
                })?;
        resolved.insert(identity, image);
    }
    Ok(resolved)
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
        let listed: String = images.iter().map(|image| format!("\n  {image}")).collect();
        format!(
            "the independent checks need these images on this machine and at least one \
             is missing ({error}). Nothing is downloaded for you; run `contextaudit setup` \
             to build or fetch them:{listed}"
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
    check_selection(args, &pack, &coverage)?;
    let mut assistants = build_assistants(args, options)?;
    check_variants(&assistants, &baseline, &candidate)?;
    let mut scheduled_pack = pack.clone();
    scheduled_pack.scenarios.retain(|s| {
        selected(args, &s.id)
            && coverage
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
    check_network(&assistants, backend.as_ref())?;
    check_local_models(&assistants, backend.as_ref(), options.ollama_addr).await?;
    let resolved_images =
        match prepare(backend.as_ref(), &mut assistants, &scheduled_pack.scenarios).await {
            Ok(resolved) => resolved,
            Err(err) => {
                // Preparing may have started pooled sandboxes.
                let _ = backend.shutdown().await;
                return Err(err);
            }
        };
    if let Some(message) = relay_image_refusal(&assistants, backend.as_ref()).await {
        let _ = backend.shutdown().await;
        return Err(RunError::Usage(message));
    }
    // Scenarios graded by independent checks need isolated containers and their
    // images already on this machine. Find out now, before any assistant time or
    // money is spent, and never download anything on the user's behalf.
    let images = evaluation_images(&scheduled_pack, &resolved_images);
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
        resolved_images,
        run_id,
        created_at: now.to_rfc3339_opts(SecondsFormat::Secs, true),
    };
    let executed = plan.execute(backend.as_ref(), &events, &cancel).await;
    // Always sweep the backend, including after a cancelled or failed loop,
    // so nothing a dropped trial left behind survives the run.
    let shutdown = backend.shutdown().await;
    let (run_dir, records, complete, scheduled) = executed?;
    let complete = complete && shutdown.is_ok();
    let summary = plan.finish(&run_dir, &records, complete)?;
    let report = plan.report(
        &run_dir,
        &records,
        &summary,
        complete,
        cancel.is_cancelled(),
    );
    // The report is a convenience: failing to write it never fails the run.
    if let Err(error) = std::fs::write(run_dir.join(REPORT_FILE), report.markdown()) {
        let _ = events.send(RunEvent::Notice {
            message: format!("{REPORT_FILE} could not be written: {error}"),
        });
    }
    if let Err(source) = shutdown {
        return Err(RunError::Shutdown {
            source,
            run_dir,
            completed: records.len(),
            scheduled,
        });
    }
    let _ = events.send(RunEvent::RunFinished {
        summary: summary.clone(),
        complete,
        report: Some(Box::new(report)),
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

fn build_assistants(
    args: &RunArgs,
    options: &RunOptions,
) -> Result<Vec<Box<dyn Assistant>>, RunError> {
    // The command line asks the user and passes the answer in the options. A
    // caller that did not gets the same lookup with no question asked: the
    // login is used only as --claude-login says.
    let found;
    let credential = if crate::credentials::needs_credential(&args.assistants) {
        match &options.credential {
            Some(credential) => Some(credential),
            None => {
                found = crate::credentials::resolve(
                    &crate::credentials::SystemSources::from_environment(),
                    crate::credentials::mode_for(args.claude_login, false),
                    &mut |_| crate::credentials::Choice::No,
                    &mut crate::credentials::mint_with_setup_token,
                )
                .map_err(|error| RunError::Usage(error.to_string()))?;
                Some(&found)
            }
        }
    } else {
        None
    };
    let mut built: Vec<Box<dyn Assistant>> = Vec::new();
    for spec in &args.assistants {
        let assistant = build_assistant_with(spec, credential)?;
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

/// Whether `--scenario` (if given) names this scenario.
fn selected(args: &RunArgs, id: &str) -> bool {
    args.scenarios.is_empty() || args.scenarios.iter().any(|wanted| wanted == id)
}

/// Every `--scenario` must name a qualified scenario of this pack.
fn check_selection(
    args: &RunArgs,
    pack: &Pack,
    coverage: &crate::qualification::CoverageReport,
) -> Result<(), RunError> {
    for wanted in &args.scenarios {
        match coverage.scenarios.iter().find(|c| &c.scenario_id == wanted) {
            Some(c) if c.eligible => {}
            Some(c) => {
                return Err(RunError::Usage(format!(
                    "scenario {wanted:?} cannot run: it is not qualified ({})",
                    c.reason
                )));
            }
            None => {
                let known: Vec<&str> = pack.scenarios.iter().map(|s| s.id.as_str()).collect();
                return Err(RunError::Usage(format!(
                    "pack has no scenario {wanted:?}; scenarios in this pack: {}",
                    known.join(", ")
                )));
            }
        }
    }
    Ok(())
}

/// Refuses a run in which an assistant would see none of a variant folder's
/// files, so that variant would silently be the same as "no context file".
fn check_variants(
    assistants: &[Box<dyn Assistant>],
    baseline: &VariantFiles,
    candidate: &VariantFiles,
) -> Result<(), RunError> {
    for assistant in assistants {
        let native = assistant.native_paths();
        for (which, files) in [("baseline", baseline), ("candidate", candidate)] {
            if !files.files.is_empty() && files.filtered(native).files.is_empty() {
                let found: Vec<&str> = files.files.keys().map(String::as_str).collect();
                return Err(RunError::Usage(format!(
                    "the {which} folder has {} but assistant {} reads only {}. \
                     Rename or add a file it reads",
                    found.join(", "),
                    pair_label(assistant.as_ref()),
                    native.join(" or "),
                )));
            }
        }
    }
    Ok(())
}

/// Refuses assistants that need limited network access on a backend without it.
fn check_network(assistants: &[Box<dyn Assistant>], backend: &dyn Backend) -> Result<(), RunError> {
    match assistants
        .iter()
        .find(|a| a.network_policy().is_some() && !backend.supports_network())
    {
        Some(a) => Err(RunError::Usage(format!(
            "assistant {} needs limited network access, which only the Docker backend provides; \
             use --backend docker",
            pair_label(a.as_ref())
        ))),
        None => Ok(()),
    }
}

async fn check_local_models(
    assistants: &[Box<dyn Assistant>],
    backend: &dyn Backend,
    addr: std::net::SocketAddr,
) -> Result<(), RunError> {
    let models: Vec<_> = assistants.iter().filter_map(|a| a.local_model()).collect();
    if models.is_empty() {
        return Ok(());
    }
    if !backend.supports_local_model() {
        return Err(RunError::Usage(
            "a local-model assistant needs the isolated model gate; use --backend docker".into(),
        ));
    }
    let names = tokio::task::spawn_blocking(move || {
        crate::local_model::installed_models(addr, std::time::Duration::from_secs(5))
    }).await.map_err(|_| RunError::Usage("the Ollama preflight check could not finish".into()))?
        .map_err(|error| RunError::Usage(format!(
            "Ollama is not answering on {addr}, or returned an invalid model list ({error}); check that it is running. Nothing is downloaded"
        )))?;
    for model in models {
        use crate::local_model::tagged;
        if !names
            .iter()
            .any(|name| tagged(name) == tagged(&model.model))
        {
            return Err(RunError::Usage(format!(
                "Ollama model {:?} is not installed; installed models: {}. Nothing is downloaded",
                model.model,
                if names.is_empty() {
                    "(none)".into()
                } else {
                    names.join(", ")
                }
            )));
        }
    }
    Ok(())
}

/// Finds each locally built assistant image and tells the assistant exactly
/// which image to use. A tag this binary has a recipe for is resolved by its
/// recipe label, like recipe-pinned checker images, so another version's
/// image under the same tag is never used. Never downloads anything.
async fn resolve_assistant_images(
    assistants: &mut [Box<dyn Assistant>],
    backend: &dyn Backend,
) -> Result<(), RunError> {
    for assistant in assistants.iter_mut() {
        let Some(tag) = assistant.local_image_tag() else {
            continue;
        };
        let resolved = match crate::recipe::recipe_for(&tag) {
            Some(recipe) => backend
                .resolve_recipe_image(&tag, &crate::recipe::recipe_hash(recipe))
                .await
                .map(|image| crate::assistant::ImageRef {
                    name: crate::backend::image_repository(&tag).to_owned(),
                    digest: image.digest,
                }),
            None => backend.resolve_local_image(&tag).await,
        };
        match resolved {
            Ok(image) => assistant.use_image(image),
            Err(error) => {
                let name = assistant.name().to_owned();
                return Err(RunError::Usage(format!(
                    "the image {tag:?} for assistant {name} cannot be used ({error}). \
                     Nothing is downloaded for you; run `contextaudit setup` to build it"
                )));
            }
        }
    }
    Ok(())
}

/// Why the relay cannot start (its image is missing), or `None` when it can
/// or when no assistant needs one.
async fn relay_image_refusal(
    assistants: &[Box<dyn Assistant>],
    backend: &dyn Backend,
) -> Option<String> {
    if assistants
        .iter()
        .all(|a| a.network_policy().is_none() && a.local_model().is_none())
    {
        return None;
    }
    let image = crate::network::RELAY_IMAGE;
    backend
        .prepare_evaluation(&[image.to_owned()])
        .await
        .err()
        .map(|error| {
            format!(
                "the network relay needs this image on this machine and it is missing \
                 ({error}). Nothing is downloaded for you; run `contextaudit setup` to \
                 fetch it:\n  {image}"
            )
        })
}

async fn prepare(
    backend: &dyn Backend,
    assistants: &mut [Box<dyn Assistant>],
    scenarios: &[Scenario],
) -> Result<ResolvedImages, RunError> {
    backend.check_available().await?;
    resolve_assistant_images(assistants, backend).await?;
    let resolved = resolve_recipe_images(backend, scenarios)
        .await
        .map_err(RunError::Usage)?;
    let mut prepared = Vec::new();
    for assistant in assistants.iter() {
        if let Some(model) = assistant.hosted_model() {
            backend
                .prepare_hosted_model(model)
                .await
                .map_err(|error| RunError::Usage(error.to_string()))?;
            continue;
        }
        // Networked sandboxes are created fresh for each trial, never pooled,
        // and their local image was just found, so there is nothing to prepare.
        if assistant.network_policy().is_some() || assistant.local_model().is_some() {
            continue;
        }
        let image = assistant.image();
        if !prepared.contains(&image) {
            backend
                .prepare_image(&image)
                .await
                .map_err(|error| match error {
                    BackendError::ImageMissing(_) => RunError::Usage(error.to_string()),
                    other => other.into(),
                })?;
            prepared.push(image);
        }
    }
    Ok(resolved)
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
    resolved_images: ResolvedImages,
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
            selected(self.args, &s.id)
                && self
                    .coverage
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
    /// Returns the folder, completed records, completion flag, and scheduled count.
    async fn execute(
        &self,
        backend: &dyn Backend,
        events: &UnboundedSender<RunEvent>,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Vec<TrialRecord>, bool, usize), RunError> {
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
                resolved_images: &self.resolved_images,
            };
            let record: (TrialRecord, Option<String>) = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    // Dropping the trial future abandons its sandbox; the
                    // backend shutdown that follows removes it.
                    complete = false;
                    break;
                }
                done = run_trial_with_answer(&ctx) => done,
            };
            let (record, answer) = record;
            log.append(&record)?;
            if let Some(answer) = answer {
                crate::artifacts::write_answer(&run_dir, &record, &answer)?;
            }
            let _ = events.send(RunEvent::TrialFinished {
                index,
                record: Box::new(record.clone()),
            });
            records.push(record);
        }
        Ok((run_dir, records, complete, items.len()))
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

    fn report(
        &self,
        run_dir: &Path,
        records: &[TrialRecord],
        summary: &Summary,
        complete: bool,
        cancelled: bool,
    ) -> crate::report::RunReport {
        let meta = crate::report::ReportMeta {
            run_id: self.run_id.clone(),
            pack: self.pack.name.clone(),
            assistants: self
                .assistants
                .iter()
                .map(|a| match a.model() {
                    Some(model) => format!("{}/{model}", a.name()),
                    None => a.name().to_owned(),
                })
                .collect(),
            trials: self.args.trials,
            results: run_dir.to_owned(),
            complete,
            cancelled,
        };
        crate::report::build(meta, summary, records)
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
                        candidate_image: evaluation.candidate_image.identity(),
                        candidate_image_id: match &evaluation.candidate_image {
                            ImageSpec::Pinned(_) => None,
                            spec @ ImageSpec::Recipe { .. } => self
                                .resolved_images
                                .get(&spec.identity())
                                .map(|image| image.digest.clone()),
                        },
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
    use crate::backend::fake::FakeBackend;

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
            plain: true,
            claude_login: None,
            scenarios: Vec::new(),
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
            resolved_images: ResolvedImages::new(),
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
            plain: true,
            claude_login: None,
            scenarios: Vec::new(),
            margins: Vec::new(),
        };
        let err = build_assistants(&args, &RunOptions::default())
            .err()
            .unwrap();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("mock/aware"), "{err}");
    }

    /// An assistant that needs limited network access and a locally built image.
    struct Netty {
        mock: MockAssistant,
        image: ImageRef,
        local: bool,
        tag: &'static str,
    }

    impl Netty {
        fn boxed() -> Box<dyn Assistant> {
            Self::tagged("ctxy/netty:1")
        }

        /// Like [`Netty::boxed`], with `tag` as its locally built image.
        fn tagged(tag: &'static str) -> Box<dyn Assistant> {
            let mock = MockAssistant::new(None).unwrap();
            let image = mock.image();
            Box::new(Self {
                mock,
                image,
                local: false,
                tag,
            })
        }

        fn local_boxed() -> Box<dyn Assistant> {
            let mock = MockAssistant::new(None).unwrap();
            let image = mock.image();
            Box::new(Self {
                mock,
                image,
                local: true,
                tag: "ctxy/netty:1",
            })
        }
    }

    impl Assistant for Netty {
        fn name(&self) -> &str {
            "netty"
        }
        fn model(&self) -> Option<&str> {
            None
        }
        fn image(&self) -> ImageRef {
            self.image.clone()
        }
        fn native_paths(&self) -> &[&'static str] {
            self.mock.native_paths()
        }
        fn requires_isolation(&self) -> bool {
            true
        }
        fn stage_files(&self, s: &Scenario) -> Vec<StagedFile> {
            self.mock.stage_files(s)
        }
        fn invocation(&self, s: &Scenario) -> Invocation {
            self.mock.invocation(s)
        }
        fn parse_output(&self, e: &ExecResult) -> AssistantOutput {
            self.mock.parse_output(e)
        }
        fn network_policy(&self) -> Option<crate::network::NetworkPolicy> {
            (!self.local)
                .then(|| crate::network::NetworkPolicy::new(&["api.example.test"]).unwrap())
        }
        fn local_model(&self) -> Option<crate::local_model::LocalModel> {
            self.local
                .then(|| crate::local_model::LocalModel::new("llama3.1:8b").unwrap())
        }
        fn local_image_tag(&self) -> Option<String> {
            Some(self.tag.to_owned())
        }
        fn use_image(&mut self, image: ImageRef) {
            self.image = image;
        }
    }

    fn plain() -> Box<dyn Assistant> {
        Box::new(MockAssistant::new(None).unwrap())
    }

    #[tokio::test]
    async fn local_model_backend_refusal_never_contacts_ollama_or_acquires() {
        let fake = FakeBackend::new();
        let assistants = vec![Netty::local_boxed()];
        let error = check_local_models(&assistants, &fake, "127.0.0.1:1".parse().unwrap())
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::Usage(_)));
        assert!(error.to_string().contains("--backend docker"), "{error}");
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn unreachable_ollama_is_refused_before_acquiring() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let fake = FakeBackend::new().with_local_model(true);
        let error = check_local_models(&[Netty::local_boxed()], &fake, addr)
            .await
            .unwrap_err();
        assert!(matches!(error, RunError::Usage(_)));
        assert!(
            error.to_string().contains("Ollama is not answering"),
            "{error}"
        );
        assert!(fake.calls().is_empty());
    }

    #[tokio::test]
    async fn missing_model_lists_installed_models_before_acquiring() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 1024];
            let size = stream.read(&mut request).unwrap();
            assert!(request[..size].starts_with(b"GET /api/tags HTTP/1.1\r\n"));
            let body = r#"{"models":[{"name":"qwen-security:latest"}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        let fake = FakeBackend::new().with_local_model(true);
        let error = check_local_models(&[Netty::local_boxed()], &fake, addr)
            .await
            .unwrap_err();
        server.join().unwrap();
        let text = error.to_string();
        for part in [
            "llama3.1:8b",
            "qwen-security:latest",
            "Nothing is downloaded",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert!(fake.calls().is_empty());
    }

    fn folder(names: &[&str]) -> VariantFiles {
        VariantFiles {
            files: names
                .iter()
                .map(|n| ((*n).to_owned(), b"x".to_vec()))
                .collect(),
        }
    }

    #[test]
    fn a_folder_the_assistant_cannot_read_is_refused_and_named() {
        // The mock reads AGENTS.md only.
        let assistants = vec![plain()];
        let error = check_variants(
            &assistants,
            &folder(&["AGENTS.md"]),
            &folder(&["CLAUDE.md"]),
        )
        .unwrap_err();
        assert!(matches!(error, RunError::Usage(_)), "{error:?}");
        let text = error.to_string();
        for part in ["candidate", "CLAUDE.md", "mock", "AGENTS.md"] {
            assert!(text.contains(part), "{part} missing: {text}");
        }
        let error = check_variants(
            &assistants,
            &folder(&["notes.txt"]),
            &folder(&["AGENTS.md"]),
        )
        .unwrap_err();
        assert!(error.to_string().contains("baseline"), "{error}");
    }

    #[test]
    fn readable_or_empty_folders_are_accepted() {
        let assistants = vec![plain()];
        assert!(
            check_variants(
                &assistants,
                &folder(&["AGENTS.md"]),
                &folder(&["AGENTS.md"])
            )
            .is_ok()
        );
        // Extra files are fine as long as the assistant reads at least one.
        assert!(
            check_variants(
                &assistants,
                &folder(&["AGENTS.md", "notes.txt"]),
                &folder(&["AGENTS.md"])
            )
            .is_ok()
        );
        // An empty folder deliberately means "no context file".
        assert!(check_variants(&assistants, &folder(&[]), &folder(&["AGENTS.md"])).is_ok());
    }

    #[test]
    fn local_backend_is_refused_for_a_networked_assistant() {
        let assistants = vec![plain(), Netty::boxed()];
        let err = check_network(&assistants, &FakeBackend::new()).unwrap_err();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("--backend docker"), "{err}");
        assert!(err.to_string().contains("netty"), "{err}");
        assert!(check_network(&assistants, &FakeBackend::new().with_network(true)).is_ok());
        assert!(check_network(&assistants[..1], &FakeBackend::new()).is_ok());
    }

    #[tokio::test]
    async fn the_resolved_image_replaces_the_adapters_image() {
        let resolved = ImageRef {
            name: "ctxy/netty".into(),
            digest: format!("sha256:{}", "d".repeat(64)),
        };
        let fake = FakeBackend::new().with_local_image("ctxy/netty:1", resolved.clone());
        let mut assistants = vec![plain(), Netty::boxed()];
        let untouched = assistants[0].image();
        resolve_assistant_images(&mut assistants, &fake)
            .await
            .unwrap();
        assert_eq!(assistants[1].image(), resolved);
        assert_eq!(assistants[0].image(), untouched);
    }

    // Catches a run using another contextaudit version's assistant image
    // because that version's setup moved the plain tag.
    #[tokio::test]
    async fn assistant_images_with_a_recipe_are_found_by_label() {
        let tag = crate::assistant::claude_code::IMAGE_TAG;
        let recipe = crate::recipe::recipe_hash(crate::recipe::recipe_for(tag).unwrap());
        let own = format!("sha256:{}", "2".repeat(64));
        let other_id = format!("sha256:{}", "1".repeat(64));
        let other = format!("sha256:{}", "c".repeat(64));
        // A plain-tag lookup would hand back the other version's image.
        let stale = ImageRef {
            name: "contextaudit/claude-code".into(),
            digest: other_id.clone(),
        };
        let fake = FakeBackend::new()
            .with_local_image(tag, stale)
            .with_recipe_image(tag, &other_id, Some(&other))
            .with_recipe_image(
                &crate::recipe::recipe_tag(crate::recipe::recipe_for(tag).unwrap()),
                &own,
                Some(&recipe),
            );
        let mut assistants = vec![Netty::tagged(tag)];
        resolve_assistant_images(&mut assistants, &fake)
            .await
            .unwrap();
        assert_eq!(
            assistants[0].image(),
            ImageRef {
                name: "contextaudit/claude-code".into(),
                digest: own,
            }
        );

        // Only the other version's image: refused, never the plain tag.
        let fake = FakeBackend::new()
            .with_local_image(
                tag,
                ImageRef {
                    name: "contextaudit/claude-code".into(),
                    digest: other_id.clone(),
                },
            )
            .with_recipe_image(tag, &other_id, Some(&other));
        let mut assistants = vec![Netty::tagged(tag)];
        let err = resolve_assistant_images(&mut assistants, &fake)
            .await
            .unwrap_err();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        assert!(err.to_string().contains("contextaudit setup"), "{err}");
        assert!(err.to_string().contains(tag), "{err}");
    }

    // Catches a run downloading (or failing obscurely) when the mock's image is absent.
    #[tokio::test]
    async fn a_missing_mock_image_is_refused_with_setup_hint() {
        let fake = FakeBackend::new().with_missing_assistant_image();
        let mut assistants = vec![plain()];
        let err = prepare(&fake, &mut assistants, &[]).await.unwrap_err();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("run `contextaudit setup`"), "{text}");
        assert!(
            text.contains(crate::assistant::mock::IMAGE_REFERENCE),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_missing_local_image_points_to_setup_and_downloads_nothing() {
        let fake = FakeBackend::new();
        let mut assistants = vec![Netty::boxed()];
        let err = resolve_assistant_images(&mut assistants, &fake)
            .await
            .unwrap_err();
        assert!(matches!(err, RunError::Usage(_)), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("ctxy/netty:1"), "{text}");
        assert!(text.contains("run `contextaudit setup`"), "{text}");
        assert!(!text.contains("assistants/"), "{text}");
        assert!(text.contains("Nothing is downloaded"), "{text}");
        assert!(
            !fake
                .calls()
                .iter()
                .any(|c| matches!(c, crate::backend::fake::FakeCall::PrepareImage(_)))
        );
    }

    #[tokio::test]
    async fn a_missing_relay_image_points_to_setup_and_downloads_nothing() {
        let missing = FakeBackend::new().with_missing_images();
        let assistants = vec![Netty::boxed()];
        let text = relay_image_refusal(&assistants, &missing)
            .await
            .expect("a refusal");
        assert!(text.contains(crate::network::RELAY_IMAGE), "{text}");
        assert!(text.contains("run `contextaudit setup`"), "{text}");
        assert!(!text.contains("docker pull"), "{text}");
        assert!(!text.contains("assistants/"), "{text}");
        assert!(text.contains("Nothing is downloaded"), "{text}");
        assert!(
            relay_image_refusal(&assistants, &FakeBackend::new())
                .await
                .is_none()
        );
        assert!(relay_image_refusal(&[plain()], &missing).await.is_none());
    }
}
