use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use clap::Parser;

use ldost::{cli::Cli, engine, guard, report};

#[tokio::main]
async fn main() -> ExitCode {
    if let Err(err) = run().await {
        eprintln!("ldost: {err:#}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

async fn run() -> Result<()> {
    let cli = Cli::parse();
    let target = guard::validate(&cli.target)?;
    guard::enforce_caps(&cli)?;
    guard::authorize(&target, cli.assume_authorized)?;

    let cfg = Arc::new(engine::Config::from_cli(&cli, &target)?);
    let _ = report::log_run_start(&target, &cfg);
    eprintln!(
        "ldost {} - {} | {}",
        env!("CARGO_PKG_VERSION"),
        target.url,
        cfg.mode_label()
    );

    let deadline = Instant::now() + cfg.duration;
    let summary = engine::run(cfg.clone(), deadline).await?;

    report::print_text(&target, &cfg, &summary);
    if let Some(path) = cli.json.as_deref() {
        report::write_json(path, &target, &cfg, &summary)?;
    }
    let _ = report::log_run_end(&target, &summary);
    Ok(())
}
