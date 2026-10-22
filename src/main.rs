#![forbid(unsafe_code)]

use clap::Parser;
use context_yield::cli::{Cli, Command, RunArgs};
use context_yield::error::{ExitCode, RunError};
use context_yield::render::plain::PlainRenderer;
use context_yield::runner::RunResult;
use context_yield::verdict::Verdict;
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
        Command::Run(args) => runtime.block_on(run(args)),
    };
    code.into()
}

async fn run(args: RunArgs) -> ExitCode {
    let cancel = CancellationToken::new();
    tokio::spawn(watch_ctrl_c(cancel.clone()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let render = tokio::spawn(async move {
        let mut renderer = PlainRenderer::new(std::io::stdout());
        while let Some(event) = rx.recv().await {
            // A closed stdout must not stop the run; artifacts still get written.
            let _ = renderer.event(&event);
        }
        renderer
    });

    let result = context_yield::runner::run(&args, tx, cancel).await;
    let renderer = render.await;
    match result {
        Ok(result) => {
            if let Ok(mut renderer) = renderer {
                let _ = renderer.finish(&result.run_dir);
            }
            exit_code(&result, args.blocking)
        }
        Err(err) => {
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

/// An incomplete run is an error even when its partial data regresses.
fn exit_code(result: &RunResult, blocking: bool) -> ExitCode {
    if !result.complete {
        ExitCode::RunError
    } else if blocking && result.summary.overall == Verdict::Regression {
        ExitCode::Regression
    } else {
        ExitCode::Ok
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
