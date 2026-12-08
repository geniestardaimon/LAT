#![forbid(unsafe_code)]

use std::fmt;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::{FromArgMatches, ValueEnum as _};

use lat::{cli::Cli, engine, form, guard, import, paths, report, threshold, tui};

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("lat: {err:#}");
            if err
                .chain()
                .any(|cause| cause.is::<clap::Error>() || cause.is::<UsageError>())
            {
                ExitCode::from(64)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}

#[derive(Debug)]
struct UsageError(String);

impl fmt::Display for UsageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

fn usage(error: anyhow::Error) -> anyhow::Error {
    UsageError(format!("{error:#}")).into()
}

async fn run() -> Result<ExitCode> {
    let matches = match <Cli as clap::CommandFactory>::command().try_get_matches() {
        Ok(matches) => matches,
        Err(err) => {
            if !err.use_stderr() {
                print!("{err}");
                return Ok(ExitCode::SUCCESS);
            }
            return Err(err.into());
        }
    };
    let mut cli = Cli::from_arg_matches(&matches)?;
    if let Some(shell) = cli.completions {
        use clap::CommandFactory;
        let mut command = Cli::command();
        clap_complete::generate(shell, &mut command, "lat", &mut std::io::stdout());
        return Ok(ExitCode::SUCCESS);
    }
    if cli.man {
        use clap::CommandFactory;
        clap_mangen::Man::new(Cli::command()).render(&mut std::io::stdout())?;
        return Ok(ExitCode::SUCCESS);
    }

    // Help-like outputs never depend on a config file being readable.
    if let Some(path) = cli.config.clone() {
        let config = form::load_config(&path)?;
        config.apply_with(&mut cli, |id| {
            matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine)
        })?;
        // Paths written in a config file are relative to that file, not to the
        // directory the tool happens to be started from.
        if let Some(dir) = path.parent() {
            let explicit =
                |id: &str| matches.value_source(id) == Some(clap::parser::ValueSource::CommandLine);
            if !explicit("scenario") {
                if let Some(scenario) = cli.scenario.as_mut() {
                    if scenario.is_relative() {
                        *scenario = dir.join(&*scenario);
                    }
                }
            }
            if !explicit("baseline") {
                if let Some(baseline) = cli.baseline.as_mut() {
                    let candidate = std::path::Path::new(baseline);
                    if candidate.is_relative() {
                        *baseline = dir.join(candidate).to_string_lossy().into_owned();
                    }
                }
            }
        }
    }
    if cli.no_http2 {
        cli.http2 = false;
    }
    if cli.no_cookie_jar {
        cli.cookie_jar = false;
    }

    if let Some(command) = cli.command.take() {
        match command {
            lat::cli::Command::Init { path } => {
                form::write_default_config(&path)?;
                println!("wrote {}", path.display());
                return Ok(ExitCode::SUCCESS);
            }
            lat::cli::Command::Compare {
                base,
                current,
                tolerance,
            } => {
                let base = base.to_string_lossy().into_owned();
                let current = current.to_string_lossy().into_owned();
                let (lines, regressed) = report::compare_reports(&base, &current, tolerance)?;
                for line in lines {
                    println!("{line}");
                }
                return Ok(if regressed {
                    ExitCode::from(2)
                } else {
                    ExitCode::SUCCESS
                });
            }
            lat::cli::Command::Import(source) => {
                let (file, out, options, kind) = match source {
                    lat::cli::ImportSource::Har {
                        file,
                        out,
                        with_checks,
                        keep_headers,
                        keep_body,
                    } => {
                        let options = import::Options {
                            with_checks,
                            keep_headers,
                            keep_body,
                        };
                        (file, out, options, "har")
                    }
                    lat::cli::ImportSource::Openapi {
                        file,
                        out,
                        keep_body,
                    } => {
                        let options = import::Options {
                            keep_body,
                            ..Default::default()
                        };
                        (file, out, options, "openapi")
                    }
                };
                let bytes = import::read_document(&file)?;
                let scenario = match kind {
                    "har" => import::from_har(&bytes, &options)?,
                    _ => import::from_openapi(&bytes, &options)?,
                };
                match out {
                    Some(path) => {
                        paths::write_private(&path, scenario.as_bytes())?;
                        println!("wrote {}", path.display());
                    }
                    None => println!("{scenario}"),
                }
                return Ok(ExitCode::SUCCESS);
            }
            lat::cli::Command::Agent {
                bind,
                token,
                tls_cert,
                tls_key,
                allow_public,
            } => {
                let token = token
                    .filter(|value| !value.is_empty())
                    .or_else(|| {
                        std::env::var("LAT_AGENT_TOKEN")
                            .ok()
                            .filter(|token| !token.is_empty())
                    })
                    .context(
                        "the agent requires a non-empty token; pass --token or set LAT_AGENT_TOKEN",
                    )?;
                let listener = tokio::net::TcpListener::bind(bind)
                    .await
                    .with_context(|| format!("cannot bind the agent to {bind}"))?;
                let local = listener.local_addr().unwrap_or(bind);
                let identity = lat::agent::identity(tls_cert, tls_key)
                    .await
                    .context("cannot prepare the agent TLS identity")?;
                println!("lat agent listening on {local}");
                println!("lat agent fingerprint sha256:{}", identity.fingerprint);
                lat::agent::serve(listener, identity, Some(token), allow_public).await?;
                return Ok(ExitCode::SUCCESS);
            }
        }
    }

    let checks = threshold::parse_all(&cli.fail_on).map_err(usage)?;

    if let Some(total) = cli.shard_total {
        let index = cli.shard_index.unwrap_or(0);
        run_shard(cli, index, total).await?;
        return Ok(ExitCode::SUCCESS);
    }
    if cli.shards > 1 {
        return run_sharded(cli, checks).await;
    }

    let wants_setup = cli.target.as_deref().map_or(true, |target| target == "tui");

    if wants_setup {
        let dropped: Vec<&str> = [
            ("--junit", cli.junit.is_some()),
            ("--ndjson", cli.ndjson.is_some()),
            ("--prometheus", cli.prometheus.is_some()),
            ("--slo", cli.slo.is_some()),
            ("--agents", cli.agents.is_some()),
            ("--shards", cli.shards > 1),
            ("--rate-min", cli.rate_min.is_some()),
            ("--rate-max", cli.rate_max.is_some()),
            ("--ws", cli.ws),
            ("--sse", cli.sse),
        ]
        .iter()
        .filter(|(_, on)| *on)
        .map(|(flag, _)| *flag)
        .collect();
        if !dropped.is_empty() {
            bail!(
                "{} cannot be set in the interactive setup; pass a target URL and the flag on the command line",
                dropped.join(", ")
            );
        }
        if !std::io::stdout().is_terminal() {
            bail!("the interactive setup needs a terminal; pass a target URL for plain mode");
        }
        engine::set_quiet(true);
        let outcome = tui::run(cli, checks.clone()).await?;
        engine::set_quiet(false);
        let Some(outcome) = outcome else {
            return Ok(ExitCode::SUCCESS);
        };
        report::print_text(&outcome.target, &outcome.cfg, &outcome.summary);
        let step_breaches = evaluate_step_thresholds(&outcome.cfg, &outcome.summary)?;
        for (step, rules) in &step_breaches {
            for rule in rules {
                eprintln!("lat: step {step} threshold breach: {rule}");
            }
        }
        let mut code = report_breaches(&outcome.checks, &outcome.summary);
        if !step_breaches.is_empty() {
            code = ExitCode::from(2);
        }
        return Ok(code);
    }

    let raw = cli.target.clone().expect("target checked above");
    let target = guard::validate(&raw).map_err(usage)?;
    guard::enforce_caps(&cli).map_err(usage)?;
    guard::authorize(&target, cli.assume_authorized).map_err(usage)?;

    let mut cfg = engine::Config::from_cli(&cli, &target)?;
    if cfg.interruptible() {
        cfg.interrupt = Some(Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let stop = cfg.interrupt.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                if let Some(flag) = stop {
                    flag.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        });
    }
    let cfg = Arc::new(cfg);
    let _ = report::log_run_start(&target, &cfg);

    let warmup = cfg
        .plan
        .as_ref()
        .map(|plan| plan.warmup)
        .unwrap_or_default();
    let deadline = checked_deadline(cfg.duration, warmup)?;
    let interactive = !cli.no_tui
        && cli.transport == lat::cli::Transport::Hyper
        && std::io::stdout().is_terminal();
    let mut interrupted = false;

    let summary = if interactive {
        let (tx, rx) = tokio::sync::watch::channel(lat::metrics::Summary::empty());
        let engine_cfg = cfg.clone();
        let handle = tokio::spawn(async move { engine::run(engine_cfg, deadline, Some(tx)).await });

        let mut terminal = ratatui::init();
        let result = drive_dashboard(&mut terminal, &target, &cfg, deadline, rx, handle).await;
        ratatui::restore();
        let (summary, quit) = result?;
        interrupted = quit;
        summary
    } else {
        eprintln!(
            "lat {} - {} | {} | {}",
            env!("CARGO_PKG_VERSION"),
            report::redact_url(target.url.as_str()),
            cfg.mode_label(),
            cfg.protocol_label()
        );
        if cfg.tls.insecure {
            eprintln!("warning: TLS certificate verification is disabled (--insecure)");
        }
        let (tx, rx) = tokio::sync::watch::channel(lat::metrics::Summary::empty());
        let engine_cfg = cfg.clone();
        let mut handle =
            tokio::spawn(async move { engine::run(engine_cfg, deadline, Some(tx)).await });
        if cfg.interruptible() {
            // The workers watch the flag and return their counters, so the
            // partial summary is real instead of an empty snapshot.
            let result = handle.await.context("the engine task panicked")??;
            if cfg
                .interrupt
                .as_ref()
                .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
            {
                interrupted = true;
                eprintln!("lat: interrupted; reporting the partial measurement");
            }
            result
        } else {
            tokio::select! {
                result = &mut handle => result.context("the engine task panicked")??,
                _ = tokio::signal::ctrl_c() => {
                    handle.abort();
                    interrupted = true;
                    eprintln!("lat: interrupted; reporting the partial measurement");
                    rx.borrow().clone()
                }
            }
        }
    };

    record_run(&cli, &target, &cfg, &summary);
    let breaches = threshold::evaluate(&checks, &summary);
    let step_breaches = evaluate_step_thresholds(&cfg, &summary)?;
    let stdout_json = cli.json.as_deref() == Some("-");
    if let Some(path) = cli.json.as_deref() {
        report::write_json(path, &target, &cfg, &summary)?;
    }
    if let Some(path) = cli.junit.as_deref() {
        report::write_junit(path, &summary, &breaches, &step_breaches)?;
    }
    if let Some(path) = cli.csv.as_deref() {
        report::write_csv(path, &summary)?;
    }
    if let Some(path) = cli.html.as_deref() {
        report::write_html(path, &target, &cfg, &summary)?;
    }
    if let Some(path) = cli.baseline.as_deref() {
        for line in report::compare_baseline(path, &summary)? {
            if stdout_json {
                eprintln!("{line}");
            } else {
                println!("{line}");
            }
        }
    }
    if !stdout_json {
        report::print_text(&target, &cfg, &summary);
    }
    let _ = report::log_run_end(&target, &summary);
    for breach in &breaches {
        eprintln!("lat: threshold breach: {breach}");
    }
    for (step, rules) in &step_breaches {
        for rule in rules {
            eprintln!("lat: step {step} threshold breach: {rule}");
        }
    }
    if interrupted {
        Ok(ExitCode::from(130))
    } else if summary.agents_failed > 0 {
        eprintln!(
            "lat: {} distributed agent(s) failed; results are incomplete",
            summary.agents_failed
        );
        Ok(ExitCode::from(2))
    } else if breaches.is_empty() && step_breaches.is_empty() {
        Ok(ExitCode::SUCCESS)
    } else {
        Ok(ExitCode::from(2))
    }
}

fn evaluate_step_thresholds(
    cfg: &engine::Config,
    summary: &lat::metrics::Summary,
) -> Result<Vec<(String, Vec<String>)>> {
    let Some(plan) = cfg.plan.as_ref() else {
        return Ok(Vec::new());
    };
    let mut breaches = Vec::new();
    for (index, step) in plan.steps.iter().enumerate() {
        if step.thresholds.is_empty() {
            continue;
        }
        let Some(step_summary) = summary.steps.get(index) else {
            continue;
        };
        let meters = threshold::Meters::from_step(step_summary);
        let rules = threshold::evaluate_rules(
            &step.thresholds,
            &meters,
            step_summary.attempted,
            step_summary.completed,
        )?;
        if !rules.is_empty() {
            breaches.push((step.name.clone(), rules));
        }
    }
    Ok(breaches)
}

fn report_breaches(checks: &[threshold::Check], summary: &lat::metrics::Summary) -> ExitCode {
    let breaches = threshold::evaluate(checks, summary);
    for breach in &breaches {
        eprintln!("lat: threshold breach: {breach}");
    }
    if breaches.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

async fn drive_dashboard(
    terminal: &mut ratatui::DefaultTerminal,
    target: &guard::Target,
    cfg: &engine::Config,
    deadline: Instant,
    mut progress: tokio::sync::watch::Receiver<lat::metrics::Summary>,
    engine: tokio::task::JoinHandle<Result<lat::metrics::Summary>>,
) -> Result<(lat::metrics::Summary, bool)> {
    use ratatui::crossterm::event::{self, Event, KeyCode, KeyModifiers};
    use std::time::Duration;

    let mut latest = lat::metrics::Summary::empty();
    let mut trend: Vec<f64> = Vec::new();
    loop {
        while event::poll(Duration::ZERO)? {
            if let Event::Key(key) = event::read()? {
                let quit = matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
                    || (key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL));
                if quit {
                    engine.abort();
                    return Ok((latest, true));
                }
            }
        }

        if progress.has_changed().unwrap_or(false) {
            latest = progress.borrow_and_update().clone();
            trend.push(latest.rps);
            if trend.len() > 120 {
                trend.remove(0);
            }
        }
        terminal
            .draw(|frame| tui::draw_dashboard(frame, target, cfg, deadline, &latest, &trend))?;

        if engine.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    engine.await?.map(|summary| (summary, false))
}

fn split(total: usize, index: usize, shards: usize) -> usize {
    total / shards + usize::from(index < total % shards)
}

#[allow(clippy::too_many_arguments)]
fn child_args(
    cli: &Cli,
    target: &str,
    index: usize,
    total: usize,
    rate: Option<u64>,
    concurrency: usize,
    workers: usize,
    out: &std::path::Path,
) -> Vec<String> {
    let mut args = vec![
        "--no-tui".to_owned(),
        "--assume-authorized".to_owned(),
        "--acknowledge-risk".to_owned(),
        target.to_owned(),
    ];
    match rate {
        Some(rate) => {
            args.push("--rate".to_owned());
            args.push(rate.to_string());
            args.push("--workers".to_owned());
            args.push(workers.to_string());
        }
        None => {
            args.push("-c".to_owned());
            args.push(concurrency.to_string());
        }
    }
    args.push("-d".to_owned());
    args.push(lat::timefmt::format_duration(cli.duration));
    args.push("-m".to_owned());
    args.push(cli.method.clone());
    args.push("--timeout".to_owned());
    args.push(cli.timeout.to_string());
    if cli.http2 {
        args.push("--http2".to_owned());
    }
    if cli.no_http2 {
        args.push("--no-http2".to_owned());
    }
    if let Some(slo) = &cli.slo {
        args.push("--slo".to_owned());
        args.push(slo.clone());
        if let Some(min) = cli.rate_min {
            args.push("--rate-min".to_owned());
            args.push(min.to_string());
        }
        if let Some(max) = cli.rate_max {
            args.push("--rate-max".to_owned());
            args.push(max.to_string());
        }
    }
    if cli.transport != lat::cli::Transport::Hyper {
        args.push("--transport".to_owned());
        args.push(
            cli.transport
                .to_possible_value()
                .expect("clap exposes the transport names")
                .get_name()
                .to_owned(),
        );
    }
    if cli.poisson {
        args.push("--poisson".to_owned());
    }
    if cli.ws {
        args.push("--ws".to_owned());
    }
    if cli.sse {
        args.push("--sse".to_owned());
    }
    if cli.ws_message != "ping" {
        args.push("--ws-message".to_owned());
        args.push(cli.ws_message.clone());
    }
    if cli.insecure {
        args.push("--insecure".to_owned());
    }
    for (flag, path) in [
        ("--ca-cert", &cli.ca_cert),
        ("--client-cert", &cli.client_cert),
        ("--client-key", &cli.client_key),
    ] {
        if let Some(path) = path {
            args.push(flag.to_owned());
            args.push(path.to_string_lossy().into_owned());
        }
    }
    if cli.cookie_jar {
        args.push("--cookie-jar".to_owned());
    }
    if cli.unlimited {
        args.push("--unlimited".to_owned());
    }
    if cli.acknowledge_risk {
        args.push("--acknowledge-risk".to_owned());
    }
    args.push("--shard-index".to_owned());
    args.push(index.to_string());
    args.push("--shard-total".to_owned());
    args.push(total.to_string());
    args.push("--shard-out".to_owned());
    args.push(out.to_string_lossy().into_owned());
    args
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct ShardSecrets {
    proxy: Option<String>,
    bearer: Option<String>,
    basic: Option<String>,
    headers: Vec<String>,
    body: Option<String>,
    authorized: bool,
}

async fn run_shard(mut cli: Cli, index: usize, total: usize) -> Result<()> {
    let raw = cli
        .target
        .clone()
        .ok_or_else(|| anyhow::anyhow!("shard {index}/{total} has no target"))?;
    let mut authorized = false;
    if std::env::var("LAT_SHARD_CHILD").as_deref() == Ok("1") {
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_ok() {
            if let Ok(secrets) = serde_json::from_str::<ShardSecrets>(line.trim()) {
                authorized = secrets.authorized;
                if cli.proxy.is_none() {
                    cli.proxy = secrets.proxy;
                }
                if cli.bearer.is_none() {
                    cli.bearer = secrets.bearer;
                }
                if cli.basic.is_none() {
                    cli.basic = secrets.basic;
                }
                if cli.headers.is_empty() {
                    cli.headers = secrets.headers;
                }
                if cli.body.is_none() {
                    cli.body = secrets.body;
                }
            }
        }
    }
    let addrs: Vec<std::net::SocketAddr> = std::env::var("LAT_SHARD_ADDRS")
        .map(|raw| {
            raw.split(',')
                .filter_map(|item| item.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    let target = if addrs.is_empty() {
        guard::validate(&raw).map_err(usage)?
    } else {
        guard::validate_pinned(&raw, addrs).map_err(usage)?
    };
    guard::enforce_caps(&cli).map_err(usage)?;
    guard::authorize(&target, authorized && cli.assume_authorized).map_err(usage)?;
    let cfg = Arc::new(engine::Config::from_cli(&cli, &target)?);
    let deadline = Instant::now()
        .checked_add(cfg.duration)
        .context("duration is too large")?;
    let data = engine::run_data(cfg, deadline, None, true).await?;
    let report = lat::shard::ShardReport::from_parts(
        &report::redact_url(target.url.as_str()),
        data.summary.elapsed_s,
        data.summary.dropped,
        &data.stats,
        &data.steps,
        &data.timeline,
    );
    let out = cli
        .shard_out
        .clone()
        .ok_or_else(|| anyhow::anyhow!("shard {index}/{total} has no output path"))?;
    report.write(&out)?;
    Ok(())
}

struct CleanupDir(std::path::PathBuf);

impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn run_sharded(cli: Cli, checks: Vec<threshold::Check>) -> Result<ExitCode> {
    if cli.shards > 32 {
        bail!("--shards accepts at most 32 local processes");
    }
    if cli.scenario.is_some() {
        bail!("--shards does not support --scenario yet; run the scenario unsharded");
    }
    if cli.ndjson.is_some() || cli.prometheus.is_some() {
        bail!("--shards does not stream per-process output; drop --ndjson/--prometheus");
    }
    let raw = cli
        .target
        .clone()
        .ok_or_else(|| anyhow::anyhow!("--shards needs a target URL"))?;
    let target = guard::validate(&raw).map_err(usage)?;
    guard::enforce_caps(&cli).map_err(usage)?;
    guard::authorize(&target, cli.assume_authorized).map_err(usage)?;

    if let Some(rate) = cli.rate {
        if rate < cli.shards as u64 {
            bail!("--shards {0} needs --rate of at least {0}", cli.shards);
        }
    } else if cli.concurrency < cli.shards {
        bail!("--shards {0} needs -c of at least {0}", cli.shards);
    }
    if cli.workers < cli.shards {
        bail!("--shards {0} needs --workers of at least {0}", cli.shards);
    }

    let dir = lat::paths::data_dir()
        .join("shards")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir)?;
    let _cleanup = CleanupDir(dir.clone());

    let mut children = Vec::new();
    for index in 0..cli.shards {
        let rate = cli.rate.map(|rate| {
            let base = rate / cli.shards as u64;
            base + u64::from((index as u64) < rate % cli.shards as u64)
        });
        let concurrency = split(cli.concurrency, index, cli.shards).max(1);
        let workers = split(cli.workers, index, cli.shards).max(1);
        let out = dir.join(format!("shard-{index}.json"));
        let args = child_args(
            &cli,
            &raw,
            index,
            cli.shards,
            rate,
            concurrency,
            workers,
            &out,
        );
        let executable = std::env::current_exe().context("cannot locate the lat executable")?;
        let pinned = target
            .addrs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let mut command = std::process::Command::new(executable);
        command
            .args(&args)
            .env("LAT_SHARD_CHILD", "1")
            .env("LAT_SHARD_ADDRS", pinned)
            .stdin(std::process::Stdio::piped());
        let mut child = command
            .spawn()
            .with_context(|| format!("could not start shard {index}"))?;
        if let Some(mut input) = child.stdin.take() {
            let secrets = ShardSecrets {
                proxy: cli.proxy.clone(),
                bearer: cli.bearer.clone(),
                basic: cli.basic.clone(),
                headers: cli.headers.clone(),
                body: cli.body.clone(),
                authorized: true,
            };
            let line = serde_json::to_string(&secrets).unwrap_or_else(|_| "{}".to_owned());
            let _ = writeln!(input, "{line}");
        }
        children.push((index, child));
    }

    let mut pending: std::collections::VecDeque<(usize, std::process::Child)> = children.into();
    while let Some((index, mut child)) = pending.pop_front() {
        let status = child.wait()?;
        if !status.success() {
            // Do not leave the sibling shards running after a failure.
            for (_, mut rest) in pending.drain(..) {
                let _ = rest.kill();
                let _ = rest.wait();
            }
            bail!("shard {index} exited with {status}");
        }
    }

    let mut reports = Vec::with_capacity(cli.shards);
    for index in 0..cli.shards {
        reports.push(lat::shard::ShardReport::read(
            &dir.join(format!("shard-{index}.json")),
        )?);
    }
    let summary = lat::shard::merge(&reports)?;
    std::fs::remove_dir_all(&dir).ok();

    let cfg = Arc::new(engine::Config::from_cli(&cli, &target)?);
    let _ = report::log_run_start(&target, &cfg);
    record_run(&cli, &target, &cfg, &summary);
    let stdout_json = cli.json.as_deref() == Some("-");
    if let Some(path) = cli.json.as_deref() {
        report::write_json(path, &target, &cfg, &summary)?;
    }
    if let Some(path) = cli.csv.as_deref() {
        report::write_csv(path, &summary)?;
    }
    if let Some(path) = cli.html.as_deref() {
        report::write_html(path, &target, &cfg, &summary)?;
    }
    if let Some(path) = cli.junit.as_deref() {
        let breaches = threshold::evaluate(&checks, &summary);
        report::write_junit(path, &summary, &breaches, &[])?;
    }
    if let Some(path) = cli.baseline.as_deref() {
        for line in report::compare_baseline(path, &summary)? {
            if stdout_json {
                eprintln!("{line}");
            } else {
                println!("{line}");
            }
        }
    }
    if !stdout_json {
        report::print_text(&target, &cfg, &summary);
    }
    let _ = report::log_run_end(&target, &summary);
    Ok(report_breaches(&checks, &summary))
}

#[cfg(test)]
mod shard_tests {
    use super::ShardSecrets;

    #[test]
    fn shard_secrets_round_trip() {
        let secrets = ShardSecrets {
            proxy: Some("http://p:8080".to_owned()),
            bearer: Some("t".to_owned()),
            basic: None,
            headers: vec!["X-Test: yes".to_owned()],
            body: Some("ping".to_owned()),
            authorized: true,
        };
        let line = serde_json::to_string(&secrets).unwrap();
        let back: ShardSecrets = serde_json::from_str(&line).unwrap();
        assert_eq!(back.proxy.as_deref(), Some("http://p:8080"));
        assert_eq!(back.bearer.as_deref(), Some("t"));
        assert_eq!(back.headers, vec!["X-Test: yes".to_owned()]);
        assert_eq!(back.body.as_deref(), Some("ping"));
        assert!(back.basic.is_none());
    }
}

fn checked_deadline(duration: std::time::Duration, warmup: std::time::Duration) -> Result<Instant> {
    let total = duration
        .checked_add(warmup)
        .context("duration is too large")?;
    Instant::now()
        .checked_add(total)
        .context("duration is too large")
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rejects_unrepresentable_deadlines() {
        assert!(checked_deadline(Duration::from_secs(u64::MAX), Duration::ZERO).is_err());
        assert!(checked_deadline(Duration::from_secs(1), Duration::from_secs(1)).is_ok());
    }
}

#[cfg(test)]
mod argv_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn child_args_do_not_carry_headers_or_body() {
        let cli = Cli::parse_from([
            "lat",
            "http://127.0.0.1/",
            "-H",
            "Authorization: Bearer secret-token",
            "-b",
            "secret-body",
        ]);
        let args = child_args(
            &cli,
            "http://127.0.0.1/",
            0,
            1,
            None,
            1,
            1,
            std::path::Path::new("shard.json"),
        );
        assert!(!args.iter().any(|arg| arg.contains("secret-token")));
        assert!(!args.iter().any(|arg| arg.contains("secret-body")));
        assert!(!args.iter().any(|arg| arg == "-H" || arg == "-b"));
    }
}

fn record_run(
    cli: &Cli,
    target: &guard::Target,
    cfg: &engine::Config,
    summary: &lat::metrics::Summary,
) {
    let data = form::FormData::from_cli(cli);
    let (archived, _) = data.storage_safe();
    let _ = form::archive_run(target.url.as_str(), &cfg.mode_label(), &archived, summary);
}
