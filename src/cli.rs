use std::path::PathBuf;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::error::ParseError;
use crate::measure::MeasureId;

const MAX_NAME_LEN: usize = 32;
const MAX_MODEL_LEN: usize = 128;
const MAX_MARGIN_PERCENT: f64 = 10_000.0;

#[derive(Debug, Parser)]
#[command(
    name = "context-yield",
    version,
    about = "Measures the real value of your context files, in isolation, with the assistants and logins you already use."
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a pack against the none, baseline and candidate variants.
    Run(RunArgs),
    /// Manage downloadable scenario packs.
    #[command(subcommand)]
    Pack(PackCommand),
}

#[derive(Debug, Subcommand)]
pub enum PackCommand {
    /// Download a pack into your per-user cache, for your own use.
    Fetch(FetchArgs),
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
    /// Scenario pack folder, or `securityeval` for the downloaded SecurityEval
    /// set (give a local folder with that name as `./securityeval`).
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
    /// Trials per scenario and variant.
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=1000))]
    pub trials: u32,
    /// Folder for run artifacts.
    #[arg(long, default_value = "./context-yield-runs")]
    pub output: PathBuf,
    /// Where trials execute.
    #[arg(long, value_enum, default_value_t = BackendKind::Docker)]
    pub backend: BackendKind,
    /// Exit 3 when the verdict is a regression.
    #[arg(long)]
    pub blocking: bool,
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
