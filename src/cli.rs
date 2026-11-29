use std::path::PathBuf;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::demo::fixtures::DemoCase;
use crate::error::ParseError;
use crate::measure::MeasureId;

const MAX_NAME_LEN: usize = 32;
const MAX_MODEL_LEN: usize = 128;
const MAX_MARGIN_PERCENT: f64 = 10_000.0;

#[derive(Debug, Parser)]
#[command(
    name = "contextaudit",
    version,
    about = "Measures the real value of your context files, in isolation, with the assistants and logins you already use."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Replay original synthetic fixtures; no assistant, checker or network.
    Demo(DemoArgs),
    /// Run a pack against the none, baseline and candidate variants.
    Run(RunArgs),
    /// List models discovered through the local OpenCode CLI.
    Models,
    /// Install and manage scenario packs.
    #[command(subcommand)]
    Pack(PackCommand),
    /// Build the assistant and checker images and pull the pinned ones. Needs
    /// Docker and network access (base images and npm packages); safe to rerun.
    Setup(SetupArgs),
}

#[derive(Debug, Args)]
pub struct SetupArgs {
    /// Limit the assistant images built to this one. Repeat for several
    /// (default: all). The Node candidate, relay and pack images are always
    /// built or pulled.
    #[arg(long = "assistant", value_enum)]
    pub assistants: Vec<SetupAssistant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SetupAssistant {
    ClaudeCode,
    Opencode,
}

#[derive(Debug, Args)]
pub struct DemoArgs {
    #[arg(long, value_enum, default_value_t = DemoCase::Improvement)]
    pub case: DemoCase,
    #[arg(long, default_value_t = 42)]
    pub seed: u64,
    /// Playback multiplier (0.1 to 20); never changes synthetic measurements.
    #[arg(long, default_value = "1", value_parser = demo_speed)]
    pub speed: f64,
    /// Start paused; requires an interactive terminal.
    #[arg(long, conflicts_with = "plain")]
    pub paused: bool,
    /// Append-only output; automatically selected when input/output is not a TTY.
    #[arg(long)]
    pub plain: bool,
    /// Optional new demo-*.json file; existing files are never overwritten.
    #[arg(long, value_parser = demo_output)]
    pub output: Option<PathBuf>,
}

fn demo_speed(value: &str) -> Result<f64, &'static str> {
    let speed: f64 = value
        .parse()
        .map_err(|_| "speed must be finite and between 0.1 and 20")?;
    if !speed.is_finite() || !(0.1..=20.0).contains(&speed) {
        return Err("speed must be finite and between 0.1 and 20");
    }
    Ok(speed)
}

fn demo_output(value: &str) -> Result<PathBuf, &'static str> {
    let path = PathBuf::from(value);
    crate::demo::export::validate_path(&path)
        .map_err(|_| "output must be a new demo-<name>.json file")?;
    Ok(path)
}

impl From<DemoArgs> for crate::demo::DemoOptions {
    fn from(args: DemoArgs) -> Self {
        Self {
            case: args.case,
            seed: args.seed,
            speed: args.speed,
            paused: args.paused,
            plain: args.plain,
            output: args.output,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum PackCommand {
    /// Install a pack from a git URL or a folder, so `--pack <name>` finds it.
    /// Git sources use your `git` and the network.
    Add(AddArgs),
    /// Show the installed packs.
    List,
    /// Delete an installed pack.
    Remove(RemoveArgs),
    /// Download a pack into your per-user cache, for your own use.
    Fetch(FetchArgs),
    /// Prove a pack's independent checks agree with five known answers and record a receipt.
    Qualify(QualifyArgs),
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// A pack folder, or a git URL (https://, ssh://, git@ or file://) with an
    /// optional `#<subfolder>` for repositories that hold several packs.
    #[arg(value_name = "SOURCE")]
    pub source: String,
    /// Replace an installed pack of the same name.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// Name of the installed pack, as `pack list` shows it.
    #[arg(value_name = "NAME")]
    pub name: String,
}

#[derive(Debug, Args)]
pub struct QualifyArgs {
    /// Pack folder to qualify; receipts are written inside it.
    #[arg(value_name = "PACK_DIR")]
    pub pack_dir: PathBuf,
    /// Qualify only this scenario (default: every scenario that has independent checks).
    #[arg(long = "scenario", value_name = "ID")]
    pub scenario: Option<String>,
}

#[derive(Debug, Args)]
pub struct FetchArgs {
    /// Pack to download.
    #[arg(value_enum)]
    pub name: DownloadablePack,
    /// Download again even when a valid copy is cached.
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DownloadablePack {
    Securityeval,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Scenario pack folder, the name of an installed pack (a folder that
    /// exists wins), or `securityeval` for the downloaded SecurityEval set
    /// (give a local folder with that name as `./securityeval`).
    #[arg(long)]
    pub pack: PathBuf,
    /// Folder holding the current context files.
    #[arg(long)]
    pub baseline: PathBuf,
    /// Folder holding the proposed context files.
    #[arg(long)]
    pub candidate: PathBuf,
    /// Assistant to run, as name or name=model. Repeat for several.
    #[arg(long = "assistant", required = true)]
    pub assistants: Vec<AssistantSpec>,
    /// Run only this scenario. Repeat for several (default: every qualified one).
    #[arg(long = "scenario", value_name = "ID")]
    pub scenarios: Vec<String>,
    /// Trials per scenario and variant.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=1000))]
    pub trials: u32,
    /// Folder for run artifacts.
    #[arg(long, default_value = "./contextaudit-runs")]
    pub output: PathBuf,
    /// Where trials execute.
    #[arg(long, value_enum, default_value_t = BackendKind::Docker)]
    pub backend: BackendKind,
    /// Use append-only progress instead of the live terminal dashboard.
    #[arg(long)]
    pub plain: bool,
    /// Exit 3 when the verdict is a regression.
    #[arg(long)]
    pub blocking: bool,
    /// Use your Claude login without asking, when no API key is set: `short`
    /// uses its short-lived token; `long` creates a token with `claude setup-token`.
    #[arg(long, value_enum, value_name = "RUN")]
    pub claude_login: Option<crate::credentials::LoginUse>,
    /// Override a measure margin, as name=value in percent. Repeat for several.
    #[arg(long = "margin")]
    pub margins: Vec<MarginOverride>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BackendKind {
    Docker,
    Local,
}

/// An assistant name with an optional model, written `name[=model]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistantSpec {
    pub name: String,
    pub model: Option<String>,
}

impl FromStr for AssistantSpec {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let invalid = || ParseError::AssistantSpec(s.to_owned());
        let (name, model) = match s.split_once('=') {
            Some((name, model)) => (name, Some(model)),
            None => (s, None),
        };
        if !valid_name(name) {
            return Err(invalid());
        }
        if let Some(model) = model
            && !valid_model(model)
        {
            return Err(invalid());
        }
        Ok(Self {
            name: name.to_owned(),
            model: model.map(str::to_owned),
        })
    }
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    name.len() <= MAX_NAME_LEN
        && first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn valid_model(model: &str) -> bool {
    (1..=MAX_MODEL_LEN).contains(&model.len())
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | ':' | '-'))
}

/// A margin override from `--margin name=value`. The value is given in percent
/// (percentage points for `pass_rate`) and stored as a fraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarginOverride {
    pub measure: MeasureId,
    pub value: f64,
}

impl FromStr for MarginOverride {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (name, value) = s
            .split_once('=')
            .ok_or_else(|| ParseError::Margin(s.to_owned()))?;
        let measure: MeasureId = name.parse()?;
        let percent: f64 = value
            .parse()
            .map_err(|_| ParseError::Margin(s.to_owned()))?;
        if !percent.is_finite() || !(0.0..=MAX_MARGIN_PERCENT).contains(&percent) {
            return Err(ParseError::Margin(s.to_owned()));
        }
        // `+ 0.0` turns -0 into 0.
        Ok(Self {
            measure,
            value: percent / 100.0 + 0.0,
        })
    }
}
