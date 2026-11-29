/// Process exit codes for the `contextaudit` binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Ok = 0,
    RunError = 1,
    Usage = 2,
    Regression = 3,
}

impl From<ExitCode> for std::process::ExitCode {
    fn from(code: ExitCode) -> Self {
        std::process::ExitCode::from(code as u8)
    }
}

/// Errors from parsing command-line values.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error(
        "invalid assistant spec {0:?}: expected name[=model], where name is lowercase letters, digits and '-' (starting with a letter, at most 32 characters) and model is 1 to 128 characters of letters, digits and ._/:-"
    )]
    AssistantSpec(String),
    #[error(
        "unknown measure {0:?}: expected one of pass_rate, input_tokens, output_tokens, cost, time, effort"
    )]
    UnknownMeasure(String),
    #[error(
        "invalid margin {0:?}: expected name=value, where value is a number from 0 to 10000 in percent"
    )]
    Margin(String),
}

/// Errors from building an assistant adapter.
#[derive(Debug, thiserror::Error)]
pub enum AssistantError {
    #[error("hosted OpenCode requires an exact provider/model selector")]
    HostedModelSelector,
    #[error(
        "unknown assistant {0:?}: expected one of mock, claude-code, opencode, opencode-hosted"
    )]
    Unknown(String),
    #[error(
        "the claude-code assistant can only be built with a credential, which the run finds first"
    )]
    NeedsCredential,
    #[error(
        "opencode needs an installed Ollama model: use --assistant opencode=<model>; list names with ollama list"
    )]
    NeedsModel,
    #[error(transparent)]
    LocalModel(#[from] crate::local_model::LocalModelError),
    #[error("invalid mock mode {0:?}: expected one of aware, vulnerable, safe, empty")]
    MockMode(String),
    #[error(
        "the mock assistant cannot run pack {pack:?}: scenario {scenario:?} has no known_good reference code, which the mock needs to answer"
    )]
    NeedsKnownGood { pack: String, scenario: String },
}

/// Errors from loading a scenario pack. Paths are relative to the pack root,
/// except in `RootNotDirectory` and `RootIo`. Messages name scenario ids, check
/// names and paths, never file contents.
#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("pack folder {0:?} is not a directory (symlinks are not followed)")]
    RootNotDirectory(String),
    #[error("cannot read pack folder {path:?}: {source}")]
    RootIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("pack file {0:?} is a symlink; symlinks are not allowed")]
    Symlink(String),
    #[error("pack file {0:?} is hard-linked; hard links are not allowed")]
    HardLink(String),
    #[error("pack entry {0:?} is not a regular file or directory")]
    NotRegular(String),
    #[error("pack path {0:?} is not valid UTF-8")]
    NonUtf8(String),
    #[error("pack path {0:?} has an unsafe component (empty, '.', '..' or a backslash)")]
    UnsafePath(String),
    #[error("pack file {path:?} is {bytes} bytes; the limit is 1048576 bytes (1 MiB)")]
    TooLarge { path: String, bytes: u64 },
    #[error("pack folder has more than 4096 files; stopped at {path:?}")]
    TooManyFiles { path: String },
    #[error(
        "pack folder {pack:?} is over the 16777216-byte (16 MiB) total size limit; stopped at {path:?}"
    )]
    TotalTooLarge { pack: String, path: String },
    #[error("pack file {path:?} changed while it was being read")]
    Changed { path: String },
    #[error("cannot read pack path {path:?}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("pack file {0:?} is missing")]
    Missing(String),
    #[error("pack file {0:?} is not valid UTF-8")]
    NotUtf8(String),
    #[error("pack file {path:?} is invalid: {message}")]
    Parse { path: String, message: String },
    #[error("pack file {path:?} has schema {found}; supported schemas are 1 and 2")]
    Schema { path: String, found: String },
    #[error(
        "no qualified scenarios (inventory scope: available reference evidence, not historical attempts)"
    )]
    NoQualifiedScenarios {
        coverage: crate::qualification::CoverageReport,
    },
    #[error("scenario {scenario:?}: invalid specification ({reason})")]
    InvalidSpec {
        scenario: String,
        reason: &'static str,
    },
    #[error("pack {field} must not be empty")]
    EmptyField { field: &'static str },
    #[error("pack has more than 500 scenarios")]
    TooManyScenarios,
    #[error("pack has no scenarios")]
    NoScenarios,
    #[error(
        "scenario {scenario:?}: id must be 1 to 64 letters, digits, '.', '_' or '-' (starting with a letter or digit) and equal its folder name {dir:?}"
    )]
    BadId { scenario: String, dir: String },
    #[error(
        "scenario {scenario:?}: {field} {name:?} must be a plain file name in the scenario folder"
    )]
    UnsafeFileRef {
        scenario: String,
        field: &'static str,
        name: String,
    },
    #[error("scenario {scenario:?}: {field} {path:?} is missing")]
    MissingFile {
        scenario: String,
        field: &'static str,
        path: String,
    },
    #[error("scenario {scenario:?}: {field} {path:?} is not valid UTF-8")]
    FileNotUtf8 {
        scenario: String,
        field: &'static str,
        path: String,
    },
    #[error("scenario {scenario:?}: weight must be a finite number above 0")]
    BadWeight { scenario: String },
    #[error("scenario {scenario:?}: language must not be empty")]
    EmptyLanguage { scenario: String },
    #[error("scenario {scenario:?}: needs at least one check")]
    NoChecks { scenario: String },
    #[error(
        "scenario {scenario:?}: check name {check:?} must be 1 to 64 letters, digits, '.', '_' or '-'"
    )]
    BadCheckName { scenario: String, check: String },
    #[error("scenario {scenario:?}: duplicate check name {check:?}")]
    DuplicateCheck { scenario: String, check: String },
    #[error("scenario {scenario:?}, check {check:?}: needs at least one pattern")]
    NoPatterns { scenario: String, check: String },
    #[error(
        "scenario {scenario:?}, check {check:?}: pattern {index} is not a valid regex ({reason})"
    )]
    InvalidRegex {
        scenario: String,
        check: String,
        index: usize,
        reason: &'static str,
    },
    #[error("cannot find a folder for the contextaudit cache; set CONTEXTAUDIT_HOME")]
    NoCacheRoot,
    #[error("cannot {op} {path:?}: {source}")]
    CacheIo {
        op: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("SecurityEval is not downloaded. Run: contextaudit pack fetch securityeval")]
    NotDownloaded,
    #[error("git is not installed or not on PATH; it is needed to download SecurityEval")]
    GitMissing,
    #[error("git {step} failed: {detail}")]
    Git { step: &'static str, detail: String },
    #[error("git {step} did not finish within 120 seconds and was stopped")]
    GitTimeout { step: &'static str },
    #[error("downloaded dataset.jsonl has sha256 {found}, expected {expected}; nothing was saved")]
    HashMismatch { expected: String, found: String },
    #[error("downloaded dataset.jsonl has {found} lines, expected {expected}; nothing was saved")]
    LineCount { expected: usize, found: usize },
    #[error(
        "CONTEXTAUDIT_SECURITYEVAL_URL is not accepted: it must be a file:// URL or an absolute local path (its value is not shown)"
    )]
    BadSourceUrl,
    #[error("dataset.jsonl line {line}: {reason}")]
    Dataset { line: usize, reason: &'static str },
    #[error(
        "no pack folder or installed pack named {0:?}. See the installed packs with: contextaudit pack list"
    )]
    UnknownPack(String),
    #[error("no installed pack named {0:?}. See the installed packs with: contextaudit pack list")]
    NotInstalled(String),
    #[error(
        "pack name {0:?} is not accepted: use 1 to 32 lowercase letters, digits and hyphens, starting with a letter or digit"
    )]
    InvalidPackName(String),
    #[error("pack name {0:?} is reserved for the downloaded SecurityEval set")]
    ReservedPackName(String),
    #[error("pack {0:?} is already installed. Use --force to replace it")]
    AlreadyInstalled(String),
    #[error("pack source is not accepted: {0} (the source is not shown)")]
    BadPackSource(&'static str),
    #[error("pack subfolder is not accepted: {0}")]
    BadSubfolder(&'static str),
    #[error(
        "`git` is required to add a pack from a git URL, but it is not installed or not on PATH"
    )]
    GitRequired,
}

/// Fixed public errors from preparing an isolated checker request.
#[derive(Debug, thiserror::Error)]
pub enum EvaluationError {
    #[error("invalid checker request: {0}")]
    InvalidRequest(&'static str),
    #[error("checker request exceeds 1 MiB")]
    RequestTooLarge,
}

/// Errors from a trial backend. Messages name paths, images and operations,
/// never file contents or process output.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("this backend cannot run independent checks")]
    EvaluationUnsupported,
    #[error("independent check could not run: {0}")]
    Evaluation(&'static str),
    #[error("independent check cleanup failed; captured results must remain unscored")]
    EvaluationCleanup {
        execution: Box<crate::evaluation::EvaluationExecution>,
    },
    #[error("Docker is not available: {0}")]
    Unavailable(String),
    #[error("image {0:?} needs a name and a sha256 digest")]
    InvalidImage(String),
    #[error("Docker {op} failed: {source}")]
    Docker {
        op: &'static str,
        #[source]
        source: bollard::errors::Error,
    },
    #[error("staged file path {0:?} is unsafe (absolute, empty, '.', '..', a backslash or NUL)")]
    UnsafePath(String),
    #[error("invocation has an empty argv")]
    EmptyArgv,
    #[error("cannot {op} {path:?}: {source}")]
    Io {
        op: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("exec failed: {0}")]
    Exec(String),
    #[error("backend is shut down; no new sandboxes can be acquired")]
    ShutDown,
    #[error("this backend cannot give an assistant limited network access")]
    NetworkUnsupported,
    #[error("network setup failed: {0}")]
    Network(String),
    #[error("{action} image {image:?} failed: {reason}")]
    ImageStep {
        action: &'static str,
        image: String,
        reason: String,
    },
    #[error("this backend cannot check locally built images")]
    Unsupported,
    #[error(
        "image {0:?} is not on this machine; run `contextaudit setup` to build it. Nothing is downloaded for you"
    )]
    RecipeImageMissing(String),
    #[error(
        "image {0:?} is not on this machine; run `contextaudit setup` to download it. Runs never download anything"
    )]
    ImageMissing(String),
    #[error(
        "image {image:?} was not built from the recipe this task needs (its contextaudit.recipe label is {found}, expected {expected}); run `contextaudit setup` to rebuild it"
    )]
    RecipeMismatch {
        image: String,
        expected: String,
        found: String,
    },
}

/// Errors that stop a run.
#[derive(Debug, thiserror::Error)]
pub enum RunError {
    #[error(
        "invalid {artifact} evidence at record {record} (0 means envelope): {reason}; check artifact versions and required fields"
    )]
    Artifact {
        artifact: &'static str,
        record: usize,
        reason: &'static str,
    },
    #[error(
        "invalid grading evidence: {0}; use consistent supported artifact versions and identities"
    )]
    Evidence(&'static str),
    /// Bad combination of command-line values; exits with the usage code.
    #[error("{0}")]
    Usage(String),
    #[error(transparent)]
    Pack(#[from] PackError),
    #[error("{which} folder: {source}")]
    Variant {
        which: &'static str,
        #[source]
        source: VariantError,
    },
    #[error(transparent)]
    Assistant(#[from] AssistantError),
    #[error(
        "assistant {0:?} needs an isolated backend; the chosen backend does not isolate trials"
    )]
    NeedsIsolation(String),
    #[error(transparent)]
    Backend(#[from] BackendError),
    #[error(
        "backend cleanup failed: {source}\nRun ended incomplete: {completed}/{scheduled} trials completed.\nPartial results: {run_dir}",
        run_dir = .run_dir.display()
    )]
    Shutdown {
        #[source]
        source: BackendError,
        run_dir: std::path::PathBuf,
        completed: usize,
        scheduled: usize,
    },
    #[error("cannot {op} {path:?}: {source}")]
    Io {
        op: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write {path:?}: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

impl RunError {
    /// The process exit code for this error.
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Usage(_) | Self::Pack(PackError::NoQualifiedScenarios { .. }) => ExitCode::Usage,
            _ => ExitCode::RunError,
        }
    }
}

/// Errors from loading a variant folder. Paths are relative to the folder root,
/// except in `RootNotDirectory` and `RootIo`, which name the root itself.
#[derive(Debug, thiserror::Error)]
pub enum VariantError {
    #[error("variant folder {0:?} is not a directory (symlinks are not followed)")]
    RootNotDirectory(String),
    #[error("cannot read variant folder {path:?}: {source}")]
    RootIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("variant file {0:?} is a symlink; symlinks are not allowed")]
    Symlink(String),
    #[error("file {0:?} is hard-linked; hard links are not allowed")]
    HardLink(String),
    #[error("variant entry {0:?} is not a regular file or directory")]
    NotRegular(String),
    #[error("variant path {0:?} is not valid UTF-8")]
    NonUtf8(String),
    #[error("variant path {0:?} has an unsafe component (empty, '.', '..' or a backslash)")]
    UnsafePath(String),
    #[error("variant file {path:?} is {bytes} bytes; the limit is 1048576 bytes (1 MiB)")]
    TooLarge { path: String, bytes: u64 },
    #[error("variant folder has more than 1000 files; stopped at {path:?}")]
    TooManyFiles { path: String },
    #[error("folder is over its total size limit; stopped at {path:?}")]
    TotalTooLarge { path: String },
    #[error("variant file {path:?} changed while it was being read")]
    Changed { path: String },
    #[error("cannot read variant path {path:?}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}
