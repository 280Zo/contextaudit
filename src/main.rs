#![forbid(unsafe_code)]

mod models;

use std::io::IsTerminal;
use std::time::{Duration, Instant};

use clap::Parser;
use contextaudit::cli::{
    AddArgs, BackendKind, Cli, Command, DemoArgs, DownloadablePack, FetchArgs, PackCommand,
    QualifyArgs, RemoveArgs, RunArgs, SetupArgs,
};
use contextaudit::credentials::{self, Credential};
use contextaudit::error::{ExitCode, RunError};
use contextaudit::events::RunEvent;
use contextaudit::pack::installed;
use contextaudit::pack::securityeval::{self, FetchOutcome};
use contextaudit::render::dashboard::terminal::LiveDashboard;
use contextaudit::render::plain::PlainRenderer;
use contextaudit::runner::RunOptions;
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
        Command::Models => runtime.block_on(models::list()),
        Command::Pack(PackCommand::Add(args)) => pack_add(&args),
        Command::Pack(PackCommand::List) => pack_list(),
        Command::Pack(PackCommand::Remove(args)) => pack_remove(&args),
        Command::Pack(PackCommand::Fetch(args)) => fetch(&args),
        Command::Pack(PackCommand::Qualify(args)) => runtime.block_on(qualify(args)),
        Command::Setup(args) => runtime.block_on(setup(&args)),
    };
    code.into()
}

fn demo(args: DemoArgs) -> ExitCode {
    match contextaudit::demo::run(args.into()) {
        Ok(()) => ExitCode::Ok,
        Err(error) => {
            eprintln!("{} | {error}", contextaudit::demo::BANNER);
            if matches!(error, contextaudit::demo::DemoError::Usage(_)) {
                ExitCode::Usage
            } else {
                ExitCode::RunError
            }
        }
    }
}

fn pack_add(args: &AddArgs) -> ExitCode {
    match installed::add(&args.source, args.force) {
        Ok(pack) => {
            let commit = pack
                .commit
                .as_deref()
                .map(|commit| format!(" at commit {commit}"))
                .unwrap_or_default();
            println!(
                "Installed pack {} from {}{commit} into {}",
                pack.name,
                pack.shown_source(),
                pack.shown_dir()
            );
            println!("Use it with: contextaudit run --pack {} ...", pack.name);
            ExitCode::Ok
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::RunError
        }
    }
}

fn pack_list() -> ExitCode {
    match installed::list() {
        Ok(packs) if packs.is_empty() => {
            println!(
                "No packs are installed. Add one with: contextaudit pack add <git URL or folder>"
            );
            ExitCode::Ok
        }
        Ok(packs) => {
            for pack in packs {
                println!(
                    "{}  {}  {}  added {}",
                    pack.name,
                    pack.shown_source(),
                    pack.shown_commit(),
                    pack.shown_added()
                );
            }
            ExitCode::Ok
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::RunError
        }
    }
}

fn pack_remove(args: &RemoveArgs) -> ExitCode {
    match installed::remove(&args.name) {
        Ok(()) => {
            println!("Removed pack {}", args.name);
            ExitCode::Ok
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::RunError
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

async fn setup(args: &SetupArgs) -> ExitCode {
    let mut stdout = std::io::stdout();
    let outcome = tokio::select! {
        result = contextaudit::setup::run(args, &mut stdout) => Some(result),
        _ = tokio::signal::ctrl_c() => None,
    };
    match outcome {
        Some(Ok(())) => ExitCode::Ok,
        Some(Err(err)) => {
            if matches!(err, RunError::Usage(_)) {
                eprintln!("error: {err}");
            } else {
                eprintln!("setup failed: {err}");
            }
            err.exit_code()
        }
        None => {
            eprintln!("Setup cancelled; images already built are kept. Run setup again to finish.");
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
    let backend = contextaudit::backend::build_backend(BackendKind::Docker, &run_id, 0);
    let outcome = tokio::select! {
        result = contextaudit::qualify::qualify(&args, backend.as_ref()) => Some(result),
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
    let (interrupt, mut interrupts) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(watch_ctrl_c(interrupt.clone()));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let render_cancel = cancel.clone();
    let interactive = !args.plain
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("dumb"));
    let render = tokio::spawn(async move {
        let mut renderer = PlainRenderer::new(std::io::stdout());
        let mut dashboard = if interactive {
            match LiveDashboard::open() {
                Ok(dashboard) => Some(dashboard),
                Err(error) => {
                    eprintln!("Dashboard unavailable; using plain output: {error}");
                    None
                }
            }
        } else {
            None
        };
        let mut heartbeat = tokio::time::interval(Duration::from_secs(30));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut frames = tokio::time::interval(Duration::from_millis(100));
        frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut metadata = Vec::new();
        loop {
            let event = tokio::select! {
                Some(()) = interrupts.recv() => {
                    if render_cancel.is_cancelled() {
                        drop(dashboard);
                        std::process::exit(ExitCode::RunError as i32);
                    }
                    render_cancel.cancel();
                    if dashboard.is_none() {
                        eprintln!("Cancelling; press Ctrl+C again to exit at once.");
                    }
                    continue;
                }
                _ = frames.tick(), if dashboard.is_some() => {
                    if let Some(active) = dashboard.as_mut() {
                        let refresh = active.poll_interrupt().and_then(|pressed| {
                            if pressed {
                                let _ = interrupt.send(());
                            }
                            active.draw(render_cancel.is_cancelled())
                        });
                        if let Err(error) = refresh {
                            dashboard = None;
                            eprintln!("Dashboard unavailable; using plain output: {error}");
                            for event in metadata.drain(..) {
                                let _ = renderer.event(&event);
                            }
                            if render_cancel.is_cancelled() {
                                eprintln!("Cancelling; press Ctrl+C again to exit at once.");
                            } else {
                                let _ = renderer.heartbeat(Instant::now());
                            }
                        }
                    }
                    continue;
                }
                _ = heartbeat.tick(), if dashboard.is_none() && !render_cancel.is_cancelled() => {
                    let _ = renderer.heartbeat(Instant::now());
                    continue;
                }
                event = rx.recv() => event,
            };
            let Some(event) = event else { break };
            // All-skipped coverage is rendered with the configuration error on
            // stderr below, using the report carried by that same error.
            if matches!(&event, RunEvent::Coverage { report } if report.qualified == 0) {
                continue;
            }
            if let Some(active) = dashboard.as_mut() {
                match active.event(event.clone()) {
                    Ok(()) if matches!(event, RunEvent::RunFinished { .. }) => {
                        let _ = active.draw(render_cancel.is_cancelled());
                        dashboard = None;
                    }
                    Ok(()) => {}
                    Err(error) => {
                        dashboard = None;
                        eprintln!("Dashboard unavailable; using plain output: {error}");
                    }
                }
            }
            if dashboard.is_none() {
                for event in metadata.drain(..) {
                    let _ = renderer.event(&event);
                }
            } else if matches!(event, RunEvent::Coverage { .. } | RunEvent::Notice { .. }) {
                metadata.push(event);
                continue;
            }
            // A closed stdout must not stop the run; artifacts still get written.
            let _ = renderer.progress(&event, dashboard.is_none());
            if matches!(event, RunEvent::TrialStarted { .. }) {
                heartbeat.reset();
            }
        }
        drop(dashboard);
        for event in metadata {
            let _ = renderer.event(&event);
        }
        renderer
    });

    let result = contextaudit::runner::run_with(&args, tx, cancel, &options).await;
    let renderer = render.await;
    match result {
        Ok(result) => {
            if let Ok(mut renderer) = renderer {
                let _ = renderer.finish(&result.run_dir);
            }
            result.exit_code(args.blocking)
        }
        Err(err) => {
            if let RunError::Pack(contextaudit::error::PackError::NoQualifiedScenarios {
                coverage,
            }) = &err
            {
                let mut renderer = PlainRenderer::new(std::io::stderr());
                let _ = renderer.event(&RunEvent::Coverage {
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
async fn watch_ctrl_c(interrupt: tokio::sync::mpsc::UnboundedSender<()>) {
    while tokio::signal::ctrl_c().await.is_ok() && interrupt.send(()).is_ok() {}
}
