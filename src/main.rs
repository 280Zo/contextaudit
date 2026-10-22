#![forbid(unsafe_code)]

use clap::Parser;
use context_yield::cli::{Cli, Command, RunArgs};
use context_yield::error::ExitCode;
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
            eprintln!("error: cannot start the async runtime: {err}");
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
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });

    let result = context_yield::runner::run(&args, tx, cancel).await;
    let _ = drain.await;
    match result {
        Ok(result) => {
            println!("Results: {}", result.run_dir.display());
            if result.complete {
                ExitCode::Ok
            } else {
                ExitCode::RunError
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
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
