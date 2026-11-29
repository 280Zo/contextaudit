use std::collections::BTreeSet;
use std::io::{self, Write};
use std::process::Stdio;
use std::time::Duration;

use contextaudit::cli::AssistantSpec;
use contextaudit::error::ExitCode;
use contextaudit::local_model::LocalModel;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const MAX_CATALOG_BYTES: u64 = 1024 * 1024;

pub async fn list() -> ExitCode {
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(15), catalog()).await else {
        eprintln!("OpenCode model discovery unavailable; check that `opencode models` works.");
        return ExitCode::RunError;
    };
    let models: BTreeSet<_> = output.lines().filter_map(model_ref).collect();
    if models.is_empty() {
        eprintln!("OpenCode model discovery unavailable; the catalog returned no model IDs.");
        return ExitCode::RunError;
    }
    let mut stdout = io::stdout().lock();
    let result = models.into_iter().try_for_each(|(provider, model)| {
        if provider == "ollama" {
            writeln!(
                stdout,
                "{provider}/{model}\t--assistant opencode={model} (requires local Ollama)"
            )
        } else {
            let selector = format!("opencode-hosted={provider}/{model}");
            if selector.parse::<AssistantSpec>().is_err() {
                return writeln!(
                    stdout,
                    "{provider}/{model}\tdiscovered only; selector exceeds CLI limits"
                );
            }
            writeln!(
                stdout,
                "{provider}/{model}\t--assistant {selector} (requires global OpenCode availability)"
            )
        }
    });
    if result.is_ok() {
        ExitCode::Ok
    } else {
        ExitCode::RunError
    }
}

async fn catalog() -> io::Result<String> {
    let mut child = Command::new("opencode")
        .arg("models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut output = Vec::new();
    let pipe = child.stdout.take().expect("stdout configured as piped");
    pipe.take(MAX_CATALOG_BYTES + 1)
        .read_to_end(&mut output)
        .await?;
    if output.len() as u64 > MAX_CATALOG_BYTES || !child.wait().await?.success() {
        return Err(io::Error::other("invalid OpenCode catalog"));
    }
    String::from_utf8(output).map_err(|_| io::Error::other("invalid OpenCode catalog text"))
}

fn model_ref(line: &str) -> Option<(&str, &str)> {
    let (provider, model) = line.split_once('/')?;
    if provider.is_empty()
        || provider.len() > 128
        || !provider
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        || LocalModel::new(model).is_err()
    {
        return None;
    }
    Some((provider, model))
}
