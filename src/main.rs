#![forbid(unsafe_code)]

use std::io::IsTerminal;

use clap::Parser;
use context_yield::cli::{
    BackendKind, Cli, Command, DemoArgs, DownloadablePack, FetchArgs, PackCommand, QualifyArgs,
    RunArgs,
};
use context_yield::credentials::{self, Credential};
use context_yield::error::{ExitCode, RunError};
use context_yield::pack::securityeval::{self, FetchOutcome};
use context_yield::render::plain::PlainRenderer;
use context_yield::runner::RunOptions;
use tokio_util::sync::CancellationToken;

fn main() -> std::process::ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => {
            let code = if err.use_stderr() {
                ExitCode::Usage
            } else {
                ExitCode::Ok
            };
            let _ = err.print();
            return code.into();
        }
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("cannot start the async runtime: {err}");
            return ExitCode::RunError.into();
        }
    };
    let code = match cli.command {
        Command::Demo(args) => demo(args),
        Command::Run(args) => runtime.block_on(run(args)),
        Command::Pack(PackCommand::Fetch(args)) => fetch(&args),
        Command::Pack(PackCommand::Qualify(args)) => runtime.block_on(qualify(args)),
    };
    code.into()
}

fn demo(args: DemoArgs) -> ExitCode {
    match context_yield::demo::run(args.into()) {
        Ok(()) => ExitCode::Ok,
        Err(error) => {
            eprintln!("{} | {error}", context_yield::demo::BANNER);
            if matches!(error, context_yield::demo::DemoError::Usage(_)) {
                ExitCode::Usage
            } else {
                ExitCode::RunError
            }
        }
    }
}

fn fetch(args: &FetchArgs) -> ExitCode {
    match args.name {
        DownloadablePack::Securityeval => {}
    }
    println!(
        "SecurityEval ({}) declares no license. The copy downloaded here is for your own use only; do not redistribute it.",
        securityeval::SOURCE_URL
    );
    match securityeval::fetch(args.force) {
        Ok(FetchOutcome::Downloaded(path)) => {
            println!("Downloaded SecurityEval to {}", path.display());
            ExitCode::Ok
        }
        Ok(FetchOutcome::AlreadyPresent(path)) => {
            println!(
                "SecurityEval is already downloaded at {}. Use --force to download it again.",
                path.display()
            );
            ExitCode::Ok
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::RunError
        }
    }
}

/// Always uses the Docker backend: the checks run in isolated containers.
async fn qualify(args: QualifyArgs) -> ExitCode {
    let run_id = format!(
        "qualify-{}-{:04x}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ"),
        rand::random::<u16>()
    );
    let backend = context_yield::backend::build_backend(BackendKind::Docker, &run_id, 0);
    let outcome = tokio::select! {
        result = context_yield::qualify::qualify(&args, backend.as_ref()) => Some(result),
        _ = tokio::signal::ctrl_c() => None,
    };
    match outcome {
        Some(Ok(report)) => {
            print!("{report}");
            report.exit_code()
        }
        Some(Err(err)) => {
            if matches!(err, RunError::Usage(_)) {
                eprintln!("error: {err}");
            } else {
                eprintln!("{err}");
            }
            err.exit_code()
        }
        None => {
            eprintln!("Cancelling; removing anything the checks created. No receipt was written.");
            if let Err(err) = backend.shutdown().await {
                eprintln!("cleanup failed: {err}");
            }
            ExitCode::RunError
        }
    }
}

/// Finds the Claude credential before anything starts, asking first when the
/// existing login would be used. Prints which credential it chose, never its value.
fn choose_credential(args: &RunArgs) -> Result<Option<Credential>, ExitCode> {
    if !credentials::needs_credential(&args.assistants) {
        return Ok(None);
    }
    let interactive = std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let mode = credentials::mode_for(args.claude_login, interactive);
    let chosen = credentials::resolve(
        &credentials::SystemSources::from_environment(),
        mode,
        &mut |offer| {
            credentials::prompt_choice(offer, &mut std::io::stdin().lock(), &mut std::io::stderr())
        },
        &mut credentials::mint_with_setup_token,
    );
    match chosen {
        Ok(credential) => {
            eprintln!("Claude credential: {}", credential.describe());
            Ok(Some(credential))
        }
        Err(error) => {
            eprintln!("error: {error}");
            Err(ExitCode::Usage)
        }
    }
}

async fn run(args: RunArgs) -> ExitCode {
    let options = match choose_credential(&args) {
        Ok(credential) => RunOptions {
            credential,
            ..RunOptions::default()
        },
        Err(code) => return code,
    };
    let cancel = CancellationToken::new();
    tokio::spawn(watch_ctrl_c(cancel.clone()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let render = tokio::spawn(async move {
        let mut renderer = PlainRenderer::new(std::io::stdout());
        while let Some(event) = rx.recv().await {
            // All-skipped coverage is rendered with the configuration error on
            // stderr below, using the report carried by that same error.
            if matches!(&event, context_yield::events::RunEvent::Coverage { report } if report.qualified == 0)
            {
                continue;
            }
            // A closed stdout must not stop the run; artifacts still get written.
            let _ = renderer.event(&event);
        }
        renderer
    });

    let result = context_yield::runner::run_with(&args, tx, cancel, &options).await;
    let renderer = render.await;
    match result {
        Ok(result) => {
            if let Ok(mut renderer) = renderer {
                let _ = renderer.finish(&result.run_dir);
            }
            result.exit_code(args.blocking)
        }
        Err(err) => {
            if let RunError::Pack(context_yield::error::PackError::NoQualifiedScenarios {
                coverage,
            }) = &err
            {
                let mut renderer = PlainRenderer::new(std::io::stderr());
                let _ = renderer.event(&context_yield::events::RunEvent::Coverage {
                    report: coverage.clone(),
                });
            }
            // Usage errors read like clap's; run errors stand on their own.
            if matches!(err, RunError::Usage(_)) {
                eprintln!("error: {err}");
            } else {
                eprintln!("{err}");
            }
            err.exit_code()
        }
    }
}

/// First Ctrl+C cancels the run; a second one exits at once.
async fn watch_ctrl_c(cancel: CancellationToken) {
    if tokio::signal::ctrl_c().await.is_err() {
        return;
    }
    eprintln!("Cancelling; press Ctrl+C again to exit at once.");
    cancel.cancel();
    if tokio::signal::ctrl_c().await.is_ok() {
        std::process::exit(ExitCode::RunError as i32);
    }
}
