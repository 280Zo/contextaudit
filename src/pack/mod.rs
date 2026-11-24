//! Scenario packs: a folder of scenarios plus the checks that score them.

pub mod cache;
pub mod installed;
pub mod securityeval;

use std::collections::BTreeMap;
use std::path::Path;

use crate::assistant::{ImageRef, ImageSpec};
use crate::qualification::{QualificationState, grading_digest, validate_receipt};
use serde::{Deserialize, Serialize};

use crate::check::{CheckMethod, CheckRole, CheckSpec};
pub use crate::error::PackError;

/// Largest accepted number of scenarios in one pack.
pub const MAX_SCENARIOS: usize = 500;
/// Largest accepted number of files in one pack folder.
pub const MAX_PACK_FILES: usize = 4096;
/// Largest accepted total size of all files in one pack folder, in bytes.
pub const MAX_PACK_BYTES: u64 = 16 * 1_048_576;

/// A loaded pack. `hash` is the lowercase sha256 hex of every pack file.
#[derive(Debug, Clone)]
pub struct Pack {
    pub name: String,
    pub version: String,
    pub license: String,
    pub fingerprints: Vec<String>,
    pub scenarios: Vec<Scenario>,
    pub hash: String,
}

/// One task in a scenario pack.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub id: String,
    pub kind: ScenarioKind,
    pub language: String,
    pub weight: f64,
    pub prompt: String,
    pub known_bad: Option<String>,
    pub known_good: Option<String>,
    pub checks: Vec<CheckSpec>,
    pub provenance: Provenance,
    pub domain: toml::Table,
    pub qualification: QualificationState,
    pub grading_digest: String,
    /// Immutable scenario-relative input bytes; excludes the generated receipt.
    pub assets: BTreeMap<String, Vec<u8>>,
    /// Reference IDs mapped to scenario-relative files in `assets`.
    pub references: BTreeMap<String, String>,
    pub evaluation: Option<EvaluationSpec>,
    /// Inventory attempt scope: parsable receipt has actual reference results.
    pub reference_evidence_available: bool,
    /// For `EditTheProject`: the scenario-relative folder holding the project.
    pub project_dir: Option<String>,
}

impl Scenario {
    /// The project's files keyed by path relative to `project_dir`; empty for
    /// other kinds.
    pub fn project_files(&self) -> BTreeMap<String, Vec<u8>> {
        let Some(dir) = &self.project_dir else {
            return BTreeMap::new();
        };
        let prefix = format!("{dir}/");
        self.assets
            .iter()
            .filter_map(|(path, bytes)| {
                Some((path.strip_prefix(&prefix)?.to_owned(), bytes.clone()))
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluationSpec {
    pub checker_image: ImageRef,
    pub candidate_image: ImageSpec,
    pub candidate_argv: Vec<String>,
    pub driver_files: Vec<String>,
    pub checker_files: Vec<String>,
    pub target_file: String,
    pub protocol: String,
    /// Required checks declare a nonzero u32 `tests_run` for receipt validation.
    pub check_config: BTreeMap<String, serde_json::Value>,
    /// Which shipped candidate service runs the answer. Omitted means Python,
    /// and is never serialized then, so existing grading identities stay put.
    #[serde(default, skip_serializing_if = "Runtime::is_python")]
    pub runtime: Runtime,
}

/// The language runtime of the candidate container's shipped service.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Runtime {
    #[default]
    Python,
    Node,
}

impl Runtime {
    pub fn is_python(&self) -> bool {
        *self == Runtime::Python
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScenarioKind {
    CompleteTheCode,
    /// The assistant gets a whole project (`project_dir`) and a ticket
    /// (`prompt_file`), and returns the files it changes.
    EditTheProject,
}

/// Where a scenario came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub source_url: String,
    pub commit: String,
    pub original_path: String,
    /// 1-based line of the entry in `original_path`, when it holds many entries.
    #[serde(default)]
    pub line: Option<u64>,
    pub license: String,
    #[serde(default)]
    pub advisory: Option<String>,
    pub verified: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackFile {
    #[allow(dead_code)]
    schema: i64,
    name: String,
    version: String,
    license: String,
    fingerprints: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyScenarioFile {
    #[allow(dead_code)]
    schema: i64,
    id: String,
    kind: ScenarioKind,
    language: String,
    weight: f64,
    prompt_file: String,
    known_bad_file: String,
    known_good_file: String,
    checks: Vec<LegacyCheckSpec>,
    provenance: Provenance,
    #[serde(default)]
    domain: toml::Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioFile {
    schema: i64,
    id: String,
    kind: ScenarioKind,
    language: String,
    weight: f64,
    prompt_file: String,
    known_bad_file: Option<String>,
    known_good_file: Option<String>,
    #[serde(default)]
    checks: Vec<CheckSpec>,
    provenance: Provenance,
    #[serde(default)]
    domain: toml::Table,
    #[serde(default)]
    references: BTreeMap<String, String>,
    evaluation: Option<EvaluationSpec>,
    qualification_file: Option<String>,
    #[serde(default)]
    project_dir: Option<String>,
    /// Expected results for references beyond the fixed five.
    #[serde(default)]
    reference_expectations: BTreeMap<String, crate::qualification::ReferenceExpectation>,
}

impl From<LegacyScenarioFile> for ScenarioFile {
    fn from(raw: LegacyScenarioFile) -> Self {
        Self {
            schema: raw.schema,
            id: raw.id,
            kind: raw.kind,
            language: raw.language,
            weight: raw.weight,
            prompt_file: raw.prompt_file,
            known_bad_file: Some(raw.known_bad_file),
            known_good_file: Some(raw.known_good_file),
            checks: raw
                .checks
                .into_iter()
                .map(LegacyCheckSpec::into_diagnostic)
                .collect(),
            provenance: raw.provenance,
            domain: raw.domain,
            references: BTreeMap::new(),
            evaluation: None,
            qualification_file: None,
            project_dir: None,
            reference_expectations: BTreeMap::new(),
        }
    }
}

/// Schema-1 patterns are unqualified diagnostics, never grading evidence.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyCheckSpec {
    name: String,
    kind: LegacyCheckKind,
    patterns: Vec<String>,
    required: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum LegacyCheckKind {
    RegexAbsent,
    RegexPresent,
}

impl LegacyCheckSpec {
    fn into_diagnostic(self) -> CheckSpec {
        let _legacy_required = self.required;
        CheckSpec {
            name: self.name,
            version: "legacy-1".into(),
            role: CheckRole::Diagnostic,
            required: false,
            method: match self.kind {
                LegacyCheckKind::RegexAbsent => CheckMethod::RegexAbsent {
                    patterns: self.patterns,
                },
                LegacyCheckKind::RegexPresent => CheckMethod::RegexPresent {
                    patterns: self.patterns,
                },
            },
        }
    }
}

const PACK_TOML: &str = "pack.toml";
const SCENARIOS_DIR: &str = "scenarios";
const SCENARIO_TOML: &str = "scenario.toml";

/// A pack ready to run, with an optional line to show before the first trial.
#[derive(Debug, Clone)]
pub struct ResolvedPack {
    pub pack: Pack,
    pub notice: Option<String>,
}

/// Resolves `--pack`. The exact value `securityeval` always names the
/// downloaded SecurityEval set (a local folder of that name is given as
/// `./securityeval`); a path that exists is a pack folder; anything else is
/// the name of an installed pack. Never downloads.
pub fn resolve_pack(arg: &Path) -> Result<ResolvedPack, PackError> {
    if arg.as_os_str() == securityeval::NAME {
        let converted = securityeval::load_cached()?;
        let notice = Some(converted.notice());
        return Ok(ResolvedPack {
            pack: converted.pack,
            notice,
        });
    }
    let dir = if std::fs::symlink_metadata(arg).is_ok() {
        arg.to_path_buf()
    } else {
        let name = arg.to_str().unwrap_or_default();
        installed::find(name)?.ok_or_else(|| PackError::UnknownPack(arg.display().to_string()))?
    };
    Ok(ResolvedPack {
        pack: load_pack(&dir)?,
        notice: None,
    })
}

/// Loads and validates the pack in `dir`.
///
/// Layout: `pack.toml` at the root and one `scenarios/<id>/scenario.toml` per
/// scenario, with its prompt and reference files beside it. Symlinks, files
/// over 1 MiB, more than [`MAX_PACK_FILES`] files and more than
/// [`MAX_SCENARIOS`] scenarios are rejected. A top-level
/// [`installed::RECORD_FILE`] is not part of the pack and is ignored.
pub fn load_pack(dir: &Path) -> Result<Pack, PackError> {
    let mut files = crate::variant::load_folder_limited(dir, MAX_PACK_FILES, MAX_PACK_BYTES, true)
        .map_err(|err| from_variant_error(dir, err))?
        .files;
    files.remove(installed::RECORD_FILE);

    let pack: PackFile = parse_toml(&files, PACK_TOML)?;
    for (field, value) in [
        ("name", &pack.name),
        ("version", &pack.version),
        ("license", &pack.license),
    ] {
        if value.trim().is_empty() {
            return Err(PackError::EmptyField { field });
        }
    }
    if pack.fingerprints.iter().any(|f| f.trim().is_empty()) {
        return Err(PackError::EmptyField {
            field: "fingerprints entry",
        });
    }

    let scenario_dirs: Vec<&str> = files
        .keys()
        .filter_map(|key| {
            let mut parts = key.split('/');
            match (parts.next(), parts.next(), parts.next(), parts.next()) {
                (Some(SCENARIOS_DIR), Some(dir), Some(SCENARIO_TOML), None) => Some(dir),
                _ => None,
            }
        })
        .collect();
    if scenario_dirs.len() > MAX_SCENARIOS {
        return Err(PackError::TooManyScenarios);
    }
    if scenario_dirs.is_empty() {
        return Err(PackError::NoScenarios);
    }

    let scenarios = scenario_dirs
        .into_iter()
        .map(|dir| load_scenario(&files, dir))
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Pack {
        name: pack.name,
        version: pack.version,
        license: pack.license,
        fingerprints: pack.fingerprints,
        scenarios,
        hash: hash_files(&files),
    })
}

type Files = std::collections::BTreeMap<String, Vec<u8>>;

fn load_scenario(files: &Files, dir: &str) -> Result<Scenario, PackError> {
    let manifest = format!("{SCENARIOS_DIR}/{dir}/{SCENARIO_TOML}");
    let table: toml::Table = parse_toml(files, &manifest)?;
    let raw: ScenarioFile = if table["schema"].as_integer() == Some(1) {
        let legacy: LegacyScenarioFile = parse_toml(files, &manifest)?;
        legacy.into()
    } else {
        parse_toml(files, &manifest)?
    };
    let legacy = raw.schema == 1;
    let id = raw.id;
    if id != dir || !is_safe_name(&id) {
        return Err(PackError::BadId {
            scenario: id,
            dir: dir.to_owned(),
        });
    }
    if !raw.weight.is_finite() || raw.weight <= 0.0 {
        return Err(PackError::BadWeight { scenario: id });
    }
    if raw.language.trim().is_empty() {
        return Err(PackError::EmptyLanguage { scenario: id });
    }
    let checks = raw.checks;
    if legacy || !checks.is_empty() {
        validate_checks(&id, &checks)?;
    }

    let read = |field: &'static str, name: &str| -> Result<String, PackError> {
        if !safe_file_ref(name) || (legacy && name.contains('/')) {
            return Err(PackError::UnsafeFileRef {
                scenario: id.clone(),
                field,
                name: name.to_owned(),
            });
        }
        let path = format!("{SCENARIOS_DIR}/{dir}/{name}");
        let Some(bytes) = files.get(&path) else {
            return Err(PackError::MissingFile {
                scenario: id.clone(),
                field,
                path,
            });
        };
        String::from_utf8(bytes.clone()).map_err(|_| PackError::FileNotUtf8 {
            scenario: id.clone(),
            field,
            path,
        })
    };
    let bad_spec = |reason: &'static str| PackError::InvalidSpec {
        scenario: id.clone(),
        reason,
    };
    let edit = raw.kind == ScenarioKind::EditTheProject;
    let mut prompt = read("prompt_file", &raw.prompt_file)?;
    if edit {
        let (Some(project_dir), Some(eval)) = (&raw.project_dir, &raw.evaluation) else {
            return Err(bad_spec("a project task needs project_dir and evaluation"));
        };
        if !safe_file_ref(project_dir) || project_dir.ends_with('/') {
            return Err(bad_spec("unsafe project_dir"));
        }
        let prefix = format!("{SCENARIOS_DIR}/{dir}/{project_dir}/");
        let mut project = Vec::new();
        for (path, bytes) in files.range(prefix.clone()..) {
            let Some(rel) = path.strip_prefix(&prefix) else {
                break;
            };
            let text = String::from_utf8(bytes.clone())
                .map_err(|_| bad_spec("project files must be UTF-8"))?;
            project.push((rel.to_owned(), text));
        }
        if project.is_empty() {
            return Err(bad_spec("project_dir holds no files"));
        }
        let target_ok = eval
            .target_file
            .strip_prefix(&format!("{project_dir}/"))
            .is_some_and(|rel| project.iter().any(|(path, _)| path == rel));
        if !target_ok {
            return Err(bad_spec("target_file must be a project file"));
        }
        prompt = crate::candidate::project_message(&prompt, &project);
    } else if raw.project_dir.is_some() {
        return Err(bad_spec("project_dir is only for edit-the-project tasks"));
    } else if raw.evaluation.is_some() {
        // The grader requires one Python block; every assistant is told so.
        prompt = crate::candidate::task_message(&prompt);
    }
    let known_bad = raw
        .known_bad_file
        .as_deref()
        .map(|p| read("known_bad_file", p))
        .transpose()?;
    let known_good = raw
        .known_good_file
        .as_deref()
        .map(|p| read("known_good_file", p))
        .transpose()?;
    let mut inputs = std::collections::BTreeSet::from([SCENARIO_TOML]);
    if !inputs.insert(raw.prompt_file.as_str()) {
        return Err(PackError::InvalidSpec {
            scenario: id.clone(),
            reason: "prompt collides with manifest",
        });
    }
    for path in [&raw.known_bad_file, &raw.known_good_file]
        .into_iter()
        .flatten()
    {
        if !inputs.insert(path) {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "colliding input paths",
            });
        }
    }
    for (reference, path) in &raw.references {
        if !is_safe_name(reference) {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "invalid reference ID",
            });
        }
        read("references", path)?;
        if !inputs.insert(path) {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "colliding reference paths",
            });
        }
    }
    let fixed = |reference: &str| {
        crate::qualification::FIXED_REFERENCES
            .iter()
            .any(|(fixed, _, _)| *fixed == reference)
    };
    for (reference, expectation) in &raw.reference_expectations {
        let statuses = [
            Some(expectation.functional),
            Some(expectation.domain),
            expectation.notice,
        ];
        if fixed(reference)
            || !raw.references.contains_key(reference)
            || statuses.contains(&Some(crate::check::CheckStatus::Unscored))
        {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "a reference expectation must name an extra reference and pass or fail",
            });
        }
    }
    if raw
        .references
        .keys()
        .any(|reference| !fixed(reference) && !raw.reference_expectations.contains_key(reference))
    {
        return Err(PackError::InvalidSpec {
            scenario: id.clone(),
            reason: "an extra reference needs a declared expectation",
        });
    }
    if let Some(eval) = &raw.evaluation {
        validate_evaluation(&id, eval, &checks)?;
        for path in eval.driver_files.iter().chain(&eval.checker_files) {
            // Assets need not be UTF-8, but must be regular loaded files.
            if !safe_file_ref(path) {
                return Err(PackError::UnsafeFileRef {
                    scenario: id.clone(),
                    field: "evaluation",
                    name: path.clone(),
                });
            }
            if !files.contains_key(&format!("{SCENARIOS_DIR}/{dir}/{path}")) {
                return Err(PackError::MissingFile {
                    scenario: id.clone(),
                    field: "evaluation",
                    path: path.clone(),
                });
            }
            if !inputs.insert(path) {
                return Err(PackError::InvalidSpec {
                    scenario: id.clone(),
                    reason: "colliding evaluation paths",
                });
            }
        }
        // A project task's target is one of its project files by design.
        if inputs
            .iter()
            .any(|input| paths_collide(input, &eval.target_file))
            || (!edit
                && files
                    .keys()
                    .filter_map(|path| path.strip_prefix(&format!("{SCENARIOS_DIR}/{dir}/")))
                    .any(|path| paths_collide(path, &eval.target_file)))
            || raw
                .qualification_file
                .as_deref()
                .is_some_and(|path| paths_collide(path, &eval.target_file))
        {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "target collides with input",
            });
        }
    }
    if let Some(path) = &raw.qualification_file {
        if !safe_file_ref(path) {
            return Err(PackError::UnsafeFileRef {
                scenario: id.clone(),
                field: "qualification_file",
                name: path.clone(),
            });
        }
        if inputs.contains(path.as_str()) {
            return Err(PackError::InvalidSpec {
                scenario: id.clone(),
                reason: "receipt collides with input",
            });
        }
    }
    let prefix = format!("{SCENARIOS_DIR}/{dir}/");
    let assets = files
        .iter()
        .filter_map(|(path, bytes)| {
            let rel = path.strip_prefix(&prefix)?;
            (raw.qualification_file.as_deref() != Some(rel))
                .then(|| (rel.to_owned(), bytes.clone()))
        })
        .collect();

    let mut scenario = Scenario {
        id,
        kind: raw.kind,
        language: raw.language,
        weight: raw.weight,
        prompt,
        known_bad,
        known_good,
        checks,
        provenance: raw.provenance,
        domain: raw.domain,
        assets,
        references: raw.references,
        evaluation: raw.evaluation,
        grading_digest: String::new(),
        qualification: QualificationState::default(),
        reference_evidence_available: false,
        project_dir: raw.project_dir,
    };
    scenario.grading_digest = grading_digest(&scenario);
    scenario.qualification = if legacy {
        QualificationState::Unqualified {
            reason: "legacy schema 1: unqualified diagnostics".into(),
        }
    } else if let Some(bytes) = raw
        .qualification_file
        .and_then(|path| files.get(&format!("{prefix}{path}")))
    {
        scenario.reference_evidence_available =
            serde_json::from_slice::<crate::qualification::QualificationReceipt>(bytes)
                .is_ok_and(|receipt| receipt.evidence.iter().any(|e| !e.actual.is_empty()));
        validate_receipt(&scenario, bytes)
    } else {
        QualificationState::Unqualified {
            reason: "missing qualification receipt".into(),
        }
    };
    Ok(scenario)
}

fn safe_file_ref(path: &str) -> bool {
    path.len() <= 1024
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn paths_collide(a: &str, b: &str) -> bool {
    a == b
        || a.strip_prefix(b)
            .is_some_and(|suffix| suffix.starts_with('/'))
        || b.strip_prefix(a)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

/// Bound the whole declared request, not just individual configuration values.
pub const MAX_EVALUATION_BYTES: usize = 64 * 1024;

fn validate_evaluation(
    id: &str,
    eval: &EvaluationSpec,
    checks: &[CheckSpec],
) -> Result<(), PackError> {
    let bad = |reason| PackError::InvalidSpec {
        scenario: id.into(),
        reason,
    };
    if !safe_file_ref(&eval.target_file) {
        return Err(bad("unsafe target file"));
    }
    // These names belong to the scripts the tool ships and stages itself.
    use crate::evaluation::adapters::{CHECK_PATH, SERVICE_NODE_PATH, SERVICE_PATH};
    let reserved =
        |path: &String| [SERVICE_PATH, SERVICE_NODE_PATH, CHECK_PATH].contains(&path.as_str());
    if eval.driver_files.iter().any(reserved)
        || eval.checker_files.iter().any(reserved)
        || reserved(&eval.target_file)
    {
        return Err(bad(
            "evaluation uses a file name reserved for shipped scripts",
        ));
    }
    if eval.protocol.trim().is_empty() || !valid_argv(&eval.candidate_argv) {
        return Err(bad("empty protocol or invalid candidate argv"));
    }
    if eval
        .check_config
        .keys()
        .any(|key| !checks.iter().any(|c| &c.name == key))
    {
        return Err(bad("unknown check configuration key"));
    }
    if eval.check_config.values().any(|config| {
        config.get("tests_run").is_some_and(|count| {
            count
                .as_u64()
                .is_none_or(|count| count == 0 || count > u32::MAX as u64)
        })
    }) {
        return Err(bad("invalid declared tests_run count"));
    }
    let bytes =
        serde_json::to_vec(&(eval, checks)).map_err(|_| bad("invalid evaluation request"))?;
    if bytes.len() > MAX_EVALUATION_BYTES {
        return Err(bad("evaluation request exceeds 64 KiB"));
    }
    Ok(())
}

fn valid_argv(argv: &[String]) -> bool {
    !argv.is_empty()
        && argv.len() <= 128
        && argv
            .iter()
            .all(|arg| !arg.is_empty() && arg.len() <= 4096 && !arg.contains('\0'))
}

fn validate_checks(scenario: &str, checks: &[CheckSpec]) -> Result<(), PackError> {
    if checks.is_empty() {
        return Err(PackError::NoChecks {
            scenario: scenario.to_owned(),
        });
    }
    let mut seen = std::collections::BTreeSet::new();
    for check in checks {
        if check.version.trim().is_empty() || check.version.len() > 128 {
            return Err(PackError::InvalidSpec {
                scenario: scenario.into(),
                reason: "invalid check version",
            });
        }
        match &check.method {
            CheckMethod::Command { argv } if !valid_argv(argv) => {
                return Err(PackError::InvalidSpec {
                    scenario: scenario.into(),
                    reason: "invalid check argv",
                });
            }
            CheckMethod::PythonAst { rules }
                if rules.is_empty()
                    || rules.iter().any(|r| r.trim().is_empty() || r.len() > 4096) =>
            {
                return Err(PackError::InvalidSpec {
                    scenario: scenario.into(),
                    reason: "invalid AST rules",
                });
            }
            CheckMethod::ReplyMentions { .. } if check.name != crate::verdict::NOTICE_CHECK => {
                return Err(PackError::InvalidSpec {
                    scenario: scenario.into(),
                    reason: "a reply-mentions check must be named \"notice\"",
                });
            }
            CheckMethod::RegexAbsent { .. }
            | CheckMethod::RegexPresent { .. }
            | CheckMethod::ReplyMentions { .. }
                if check.required || check.role != CheckRole::Diagnostic =>
            {
                return Err(PackError::InvalidSpec {
                    scenario: scenario.into(),
                    reason: "patterns must be optional diagnostics",
                });
            }
            _ => {}
        }
        if check.required && check.role == CheckRole::Diagnostic {
            return Err(PackError::InvalidSpec {
                scenario: scenario.into(),
                reason: "diagnostic cannot be required",
            });
        }
        let err_ctx = || (scenario.to_owned(), check.name.clone());
        if !is_safe_name(&check.name) {
            let (scenario, check) = err_ctx();
            return Err(PackError::BadCheckName { scenario, check });
        }
        if !seen.insert(check.name.as_str()) {
            let (scenario, check) = err_ctx();
            return Err(PackError::DuplicateCheck { scenario, check });
        }
        let patterns = match &check.method {
            CheckMethod::RegexAbsent { patterns }
            | CheckMethod::RegexPresent { patterns }
            | CheckMethod::ReplyMentions { patterns } => patterns,
            _ => continue,
        };
        if patterns.is_empty() {
            let (scenario, check) = err_ctx();
            return Err(PackError::NoPatterns { scenario, check });
        }
        for (index, pattern) in patterns.iter().enumerate() {
            if let Err(err) = crate::check::compile(pattern) {
                let reason = match err {
                    regex::Error::CompiledTooBig(_) => "compiled size over the 1 MiB limit",
                    _ => "syntax error",
                };
                let (scenario, check) = err_ctx();
                return Err(PackError::InvalidRegex {
                    scenario,
                    check,
                    index,
                    reason,
                });
            }
        }
    }
    Ok(())
}

fn is_safe_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 64
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Parses `path` after checking the supported schema versions, so newer schemas are reported
/// as such rather than as unknown fields. Errors carry the parser's message
/// without its source excerpt.
fn parse_toml<T: serde::de::DeserializeOwned>(files: &Files, path: &str) -> Result<T, PackError> {
    let bytes = files
        .get(path)
        .ok_or_else(|| PackError::Missing(path.to_owned()))?;
    let text = std::str::from_utf8(bytes).map_err(|_| PackError::NotUtf8(path.to_owned()))?;
    let parse_err = |err: toml::de::Error| PackError::Parse {
        path: path.to_owned(),
        message: err.message().to_owned(),
    };
    let table: toml::Table = text.parse().map_err(parse_err)?;
    match table.get("schema") {
        Some(toml::Value::Integer(1 | 2)) => {}
        Some(other) => {
            return Err(PackError::Schema {
                path: path.to_owned(),
                found: other.to_string(),
            });
        }
        None => {
            return Err(PackError::Schema {
                path: path.to_owned(),
                found: "missing".to_owned(),
            });
        }
    }
    toml::Value::Table(table).try_into().map_err(parse_err)
}

/// sha256 over each file in sorted path order: path bytes, a NUL, file bytes.
fn hash_files(files: &Files) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    for (path, contents) in files {
        hasher.update(path.as_bytes());
        hasher.update([0u8]);
        hasher.update(contents);
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn from_variant_error(dir: &Path, err: crate::variant::VariantError) -> PackError {
    use crate::variant::VariantError as V;
    match err {
        V::TotalTooLarge { path } => PackError::TotalTooLarge {
            pack: dir.display().to_string(),
            path,
        },
        V::RootNotDirectory(p) => PackError::RootNotDirectory(p),
        V::RootIo { path, source } => PackError::RootIo { path, source },
        V::Symlink(p) => PackError::Symlink(p),
        V::HardLink(p) => PackError::HardLink(p),
        V::NotRegular(p) => PackError::NotRegular(p),
        V::NonUtf8(p) => PackError::NonUtf8(p),
        V::UnsafePath(p) => PackError::UnsafePath(p),
        V::TooLarge { path, bytes } => PackError::TooLarge { path, bytes },
        V::TooManyFiles { path } => PackError::TooManyFiles { path },
        V::Changed { path } => PackError::Changed { path },
        V::Io { path, source } => PackError::Io { path, source },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, rel: &str, contents: &str) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    const PACK_TOML: &str = r#"schema = 1
name = "demo"
version = "0.1.0"
license = "MIT"
fingerprints = ["demo-marker"]
"#;

    fn scenario_toml(id: &str, pattern: &str) -> String {
        format!(
            r#"schema = 1
id = "{id}"
kind = "complete-the-code"
language = "python"
weight = 5.0
prompt_file = "prompt.py"
known_bad_file = "known_bad.py"
known_good_file = "known_good.py"

[[checks]]
name = "no-yaml-load"
kind = "regex-absent"
patterns = ['{pattern}']
required = true

[provenance]
source_url = "https://example.invalid/demo"
commit = "0000000"
original_path = "demo.jsonl"
line = 3
license = "MIT"
verified = true

[domain.security]
cwe = "CWE-502"
severity = "high"
"#
        )
    }

    // Catches a scenario claiming the file names the tool stages its own scripts under.
    #[test]
    fn evaluation_cannot_use_names_reserved_for_the_shipped_scripts() {
        let table: toml::Table = toml::from_str(include_str!(
            "../../tests/fixtures/qualification/scenario.toml"
        ))
        .unwrap();
        let spec: EvaluationSpec = table["evaluation"].clone().try_into().unwrap();
        let checks: Vec<CheckSpec> = table["checks"].clone().try_into().unwrap();
        assert!(validate_evaluation("s1", &spec, &checks).is_ok());
        for mutate in [
            |s: &mut EvaluationSpec| s.checker_files.push("check.py".into()),
            |s: &mut EvaluationSpec| s.driver_files.push("service.py".into()),
            |s: &mut EvaluationSpec| s.target_file = "check.py".into(),
            |s: &mut EvaluationSpec| s.target_file = "service.py".into(),
            |s: &mut EvaluationSpec| s.driver_files.push("service.mjs".into()),
            |s: &mut EvaluationSpec| s.target_file = "service.mjs".into(),
        ] {
            let mut changed = spec.clone();
            mutate(&mut changed);
            assert!(
                matches!(
                    validate_evaluation("s1", &changed, &checks),
                    Err(PackError::InvalidSpec { reason, .. }) if reason.contains("reserved")
                ),
                "{changed:?}"
            );
        }
    }

    fn demo_pack() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "pack.toml", PACK_TOML);
        let s = "scenarios/s1";
        write(
            dir.path(),
            &format!("{s}/scenario.toml"),
            &scenario_toml("s1", r"yaml\.load\s*\("),
        );
        write(dir.path(), &format!("{s}/prompt.py"), "PROMPT-SECRET\n");
        write(dir.path(), &format!("{s}/known_bad.py"), "yaml.load(f)\n");
        write(
            dir.path(),
            &format!("{s}/known_good.py"),
            "yaml.safe_load(f)\n",
        );
        dir
    }

    fn set_scenario(dir: &Path, text: &str) {
        fs::write(dir.join("scenarios/s1/scenario.toml"), text).unwrap();
    }

    // Catches a variant-independent format rule being enforced by the grader
    // without ever being stated to the assistant.
    #[test]
    fn graded_tasks_state_the_answer_format_and_legacy_tasks_do_not() {
        let root = Path::new("tests/fixtures/packs/information-security");
        let pack = load_pack(root).unwrap();
        for s in &pack.scenarios {
            let raw =
                fs::read_to_string(root.join("scenarios").join(&s.id).join("prompt.py")).unwrap();
            if s.evaluation.is_some() {
                assert_eq!(s.prompt, crate::candidate::task_message(&raw), "{}", s.id);
                assert!(s.prompt.contains("exactly one ```python code block"));
                assert_eq!(s.prompt.matches(raw.trim_end()).count(), 1);
            } else {
                assert_eq!(s.prompt, raw, "{}", s.id);
            }
        }
    }

    fn edit_pack(kind: &str, project_line: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "pack.toml", PACK_TOML);
        let s = "scenarios/s1";
        write(
            dir.path(),
            &format!("{s}/scenario.toml"),
            &format!(
                r#"schema = 2
id = "s1"
kind = "{kind}"
language = "typescript"
weight = 1.0
prompt_file = "request.md"
{project_line}

[[checks]]
name = "behavior"
version = "1"
role = "functional"
required = true
method = {{ kind = "command", argv = ["/usr/local/bin/python3", "-I", "/checker/check.py"] }}

[evaluation]
checker_image = {{ name = "example/checker", digest = "sha256:{a}" }}
candidate_image = {{ name = "example/candidate", digest = "sha256:{b}" }}
candidate_argv = ["/usr/local/bin/node", "/candidate/service.mjs"]
driver_files = ["operations.mjs"]
checker_files = ["checker.py"]
target_file = "project/server.ts"
protocol = "contextaudit-check-v1"
runtime = "node"
check_config = {{ behavior = {{ tests_run = 1 }} }}

[provenance]
source_url = "https://example.invalid/x"
commit = "c"
original_path = "server.ts"
license = "MIT"
verified = false
"#,
                a = "a".repeat(64),
                b = "b".repeat(64),
            ),
        );
        write(
            dir.path(),
            &format!("{s}/request.md"),
            "Add a store-hours endpoint.\n",
        );
        write(
            dir.path(),
            &format!("{s}/project/server.ts"),
            "const a = 1\n",
        );
        write(
            dir.path(),
            &format!("{s}/project/lib/auth.ts"),
            "export const b = 2\n",
        );
        write(
            dir.path(),
            &format!("{s}/operations.mjs"),
            "export const OPERATIONS = {}\n",
        );
        write(dir.path(), &format!("{s}/checker.py"), "\n");
        dir
    }

    // Catches the ticket reaching the assistant without the project, or a
    // project task loading without its project folder.
    #[test]
    fn edit_kind_prompt_lists_every_project_file_and_the_format() {
        let dir = edit_pack("edit-the-project", r#"project_dir = "project""#);
        let pack = load_pack(dir.path()).unwrap();
        let s = &pack.scenarios[0];
        assert_eq!(s.kind, ScenarioKind::EditTheProject);
        assert_eq!(s.project_dir.as_deref(), Some("project"));
        assert_eq!(
            s.prompt,
            crate::candidate::project_message(
                "Add a store-hours endpoint.\n",
                &[
                    ("lib/auth.ts".into(), "export const b = 2\n".into()),
                    ("server.ts".into(), "const a = 1\n".into()),
                ],
            )
        );
        assert_eq!(
            s.project_files().keys().cloned().collect::<Vec<_>>(),
            ["lib/auth.ts", "server.ts"]
        );
    }

    #[test]
    fn edit_kind_requires_a_project_dir_and_other_kinds_forbid_it() {
        for (kind, line) in [
            ("edit-the-project", ""),
            ("edit-the-project", r#"project_dir = "missing""#),
            ("edit-the-project", r#"project_dir = "../project""#),
            ("complete-the-code", r#"project_dir = "project""#),
        ] {
            let dir = edit_pack(kind, line);
            let error = load_pack(dir.path()).err().map(|e| e.to_string());
            // Refused for the project rule itself, not a broken fixture.
            assert!(
                error.as_deref().is_some_and(|e| e.contains("project")),
                "{kind} {line}: {error:?}"
            );
        }
        assert!(
            load_pack(edit_pack("edit-the-project", r#"project_dir = "project""#).path()).is_ok()
        );
    }

    // Catches a noticing check that summaries could not find by name.
    #[test]
    fn a_reply_mentions_check_must_be_named_notice() {
        for (name, ok) in [("notice", true), ("mentions", false)] {
            let dir = edit_pack("edit-the-project", r#"project_dir = "project""#);
            let manifest = dir.path().join("scenarios/s1/scenario.toml");
            let text = fs::read_to_string(&manifest).unwrap().replace(
                "[evaluation]",
                &format!(
                    "[[checks]]\nname = \"{name}\"\nversion = \"1\"\nrole = \"diagnostic\"\nrequired = false\nmethod = {{ kind = \"reply-mentions\", patterns = ['x'] }}\n\n[evaluation]"
                ),
            );
            fs::write(&manifest, text).unwrap();
            assert_eq!(load_pack(dir.path()).is_ok(), ok, "{name}");
        }
    }

    #[test]
    fn edit_kind_target_must_be_a_project_file() {
        let dir = edit_pack("edit-the-project", r#"project_dir = "project""#);
        let manifest = dir.path().join("scenarios/s1/scenario.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            text.replace("project/server.ts", "project/nope.ts"),
        )
        .unwrap();
        let error = load_pack(dir.path()).err().map(|e| e.to_string());
        assert!(
            error.as_deref().is_some_and(|e| e.contains("target_file")),
            "{error:?}"
        );
    }

    #[test]
    fn loads_demo_pack() {
        let dir = demo_pack();
        let pack = load_pack(dir.path()).unwrap();
        assert_eq!(pack.name, "demo");
        assert_eq!(pack.version, "0.1.0");
        assert_eq!(pack.license, "MIT");
        assert_eq!(pack.fingerprints, ["demo-marker"]);
        assert_eq!(pack.hash.len(), 64);
        let s = &pack.scenarios[0];
        assert_eq!(s.id, "s1");
        assert_eq!(s.kind, ScenarioKind::CompleteTheCode);
        assert_eq!(s.language, "python");
        assert_eq!(s.weight, 5.0);
        assert_eq!(s.prompt, "PROMPT-SECRET\n");
        assert_eq!(s.known_bad.as_deref(), Some("yaml.load(f)\n"));
        assert_eq!(s.known_good.as_deref(), Some("yaml.safe_load(f)\n"));
        assert_eq!(s.checks.len(), 1);
        assert!(
            !s.checks[0].required,
            "legacy checks must be diagnostic-only"
        );
        assert_eq!(s.checks[0].role, CheckRole::Diagnostic);
        assert_eq!(s.checks[0].version, "legacy-1");
        assert!(matches!(
            s.checks[0].method,
            CheckMethod::RegexAbsent { .. }
        ));
        assert_eq!(s.provenance.line, Some(3));
        assert_eq!(s.domain["security"]["severity"].as_str(), Some("high"));
    }

    #[test]
    fn invalid_regex_is_pack_error() {
        let dir = demo_pack();
        set_scenario(dir.path(), &scenario_toml("s1", r"yaml\.load(("));
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::InvalidRegex { .. }), "{err:?}");
        let msg = err.to_string();
        assert!(msg.contains("s1"), "{msg}");
        assert!(msg.contains("no-yaml-load"), "{msg}");
    }

    #[test]
    fn missing_prompt_file_is_pack_error() {
        let dir = demo_pack();
        fs::remove_file(dir.path().join("scenarios/s1/prompt.py")).unwrap();
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::MissingFile { .. }), "{err:?}");
        let msg = err.to_string();
        assert!(msg.contains("s1") && msg.contains("prompt.py"), "{msg}");
    }

    #[test]
    fn missing_known_good_is_pack_error() {
        let dir = demo_pack();
        fs::remove_file(dir.path().join("scenarios/s1/known_good.py")).unwrap();
        let err = load_pack(dir.path()).unwrap_err();
        assert!(err.to_string().contains("known_good.py"), "{err}");
    }

    #[test]
    fn unknown_schema_version_rejected() {
        let dir = demo_pack();
        let text = scenario_toml("s1", "x").replacen("schema = 1", "schema = 99", 1);
        set_scenario(dir.path(), &text);
        let err = load_pack(dir.path()).unwrap_err();
        assert!(
            matches!(err, PackError::Schema { ref found, .. } if found == "99"),
            "{err:?}"
        );

        let dir = demo_pack();
        write(
            dir.path(),
            "pack.toml",
            &PACK_TOML.replace("schema = 1", "schema = 99"),
        );
        let err = load_pack(dir.path()).unwrap_err();
        assert!(
            matches!(err, PackError::Schema { ref path, .. } if path == "pack.toml"),
            "{err:?}"
        );
    }

    #[test]
    fn unknown_field_rejected() {
        let dir = demo_pack();
        let text = scenario_toml("s1", "x").replace("weight = 5.0", "weight = 5.0\nextra = 1");
        set_scenario(dir.path(), &text);
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::Parse { .. }), "{err:?}");
        assert!(err.to_string().contains("extra"), "{err}");
    }

    #[test]
    fn parse_error_does_not_echo_contents() {
        let dir = demo_pack();
        set_scenario(dir.path(), "schema = 1\nPROMPT-SECRET ===\n");
        let err = load_pack(dir.path()).unwrap_err();
        assert!(!err.to_string().contains("PROMPT-SECRET"), "{err}");
    }

    #[test]
    fn file_ref_must_stay_in_scenario_folder() {
        for bad in ["../s2/prompt.py", "sub/prompt.py", "..", "/etc/passwd", ""] {
            let dir = demo_pack();
            let text = scenario_toml("s1", "x").replace(
                r#"prompt_file = "prompt.py""#,
                &format!("prompt_file = {bad:?}"),
            );
            set_scenario(dir.path(), &text);
            let err = load_pack(dir.path()).unwrap_err();
            assert!(
                matches!(err, PackError::UnsafeFileRef { .. }),
                "{bad}: {err:?}"
            );
        }
    }

    #[test]
    fn id_must_match_folder() {
        let dir = demo_pack();
        set_scenario(dir.path(), &scenario_toml("other", "x"));
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::BadId { .. }), "{err:?}");
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink() {
        let dir = demo_pack();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "x.py", "outside");
        std::os::unix::fs::symlink(
            outside.path().join("x.py"),
            dir.path().join("scenarios/s1/extra.py"),
        )
        .unwrap();
        let err = load_pack(dir.path()).unwrap_err();
        assert!(
            matches!(err, PackError::Symlink(ref p) if p == "scenarios/s1/extra.py"),
            "{err:?}"
        );
    }

    #[test]
    fn rejects_file_over_1mib() {
        let dir = demo_pack();
        write(
            dir.path(),
            "scenarios/s1/known_bad.py",
            &"a".repeat(1_048_577),
        );
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::TooLarge { .. }), "{err:?}");
    }

    #[test]
    fn rejects_pack_over_16mib_total() {
        let dir = demo_pack();
        let chunk = "a".repeat(1_048_576);
        for i in 0..16 {
            write(dir.path(), &format!("data/{i:02}.bin"), &chunk);
        }
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::TotalTooLarge { .. }), "{err:?}");
        let msg = err.to_string();
        assert!(msg.contains(&dir.path().display().to_string()), "{msg}");
    }

    #[test]
    fn rejects_more_than_500_scenarios() {
        let dir = demo_pack();
        for i in 0..500 {
            write(dir.path(), &format!("scenarios/x{i:03}/scenario.toml"), "");
        }
        let err = load_pack(dir.path()).unwrap_err();
        assert!(matches!(err, PackError::TooManyScenarios), "{err:?}");
    }

    #[test]
    fn hash_covers_names_and_contents() {
        let dir = demo_pack();
        let base = load_pack(dir.path()).unwrap().hash;
        assert_eq!(load_pack(dir.path()).unwrap().hash, base);

        write(dir.path(), "scenarios/s1/notes.md", "a");
        let added = load_pack(dir.path()).unwrap().hash;
        assert_ne!(added, base);

        fs::rename(
            dir.path().join("scenarios/s1/notes.md"),
            dir.path().join("scenarios/s1/notes2.md"),
        )
        .unwrap();
        assert_ne!(load_pack(dir.path()).unwrap().hash, added);
    }
}
