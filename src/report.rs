use std::fs::{create_dir_all, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::Serialize;

use crate::engine::Config;
use crate::guard::Target;
use crate::metrics::Summary;

pub fn print_text(target: &Target, cfg: &Config, summary: &Summary) {
    let latency = &summary.latency_ms;
    let ttfb = &summary.ttfb_ms;

    println!();
    println!(
        "LDoST {} - authorized load analysis",
        env!("CARGO_PKG_VERSION")
    );
    println!("target      {}", target.url);
    println!("mode        {}", cfg.mode_label());
    println!("elapsed     {:.2}s", summary.elapsed_s);
    println!();
    println!(
        "requests    {} attempted, {} completed, {} ok",
        summary.attempted, summary.completed, summary.ok
    );
    println!("errors      {} transport/timeout", summary.transport_errors);
    println!("rate        {:.1} req/s", summary.rps);
    println!("throughput  {}", throughput_label(summary.throughput_mib_s));
    if summary.dropped > 0 {
        println!(
            "dropped     {} scheduled requests (queue full)",
            summary.dropped
        );
    }
    println!();
    println!(
        "latency ms  p50 {:.2}  p90 {:.2}  p99 {:.2}  p99.9 {:.2}",
        latency.p50, latency.p90, latency.p99, latency.p999
    );
    println!(
        "            min {:.2}  mean {:.2}  stdev {:.2}  max {:.2}",
        latency.min, latency.mean, latency.stdev, latency.max
    );
    if ttfb.p50 > 0.0 {
        println!(
            "ttfb ms     p50 {:.2}  p90 {:.2}  p99 {:.2}  p99.9 {:.2}",
            ttfb.p50, ttfb.p90, ttfb.p99, ttfb.p999
        );
    }
    if !summary.status_codes.is_empty() {
        let codes: Vec<String> = summary
            .status_codes
            .iter()
            .map(|(code, count)| format!("{code}={count}"))
            .collect();
        println!("status      {}", codes.join("  "));
    }
    println!();
}

fn throughput_label(mib_per_second: f64) -> String {
    if mib_per_second >= 1.0 {
        format!("{mib_per_second:.2} MiB/s")
    } else if mib_per_second * 1024.0 >= 1.0 {
        format!("{:.1} KiB/s", mib_per_second * 1024.0)
    } else {
        format!("{:.0} B/s", mib_per_second * 1_048_576.0)
    }
}

#[derive(Serialize)]
struct JsonReport<'a> {
    tool: &'static str,
    version: &'static str,
    target: &'a str,
    mode: &'a str,
    started_unix: u64,
    summary: &'a Summary,
}

pub fn write_json(path: &str, target: &Target, cfg: &Config, summary: &Summary) -> Result<()> {
    let mode = cfg.mode_label();
    let report = JsonReport {
        tool: "ldost",
        version: env!("CARGO_PKG_VERSION"),
        target: target.url.as_str(),
        mode: &mode,
        started_unix: SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
        summary,
    };
    let json = serde_json::to_string_pretty(&report)?;

    if path == "-" {
        println!("{json}");
    } else {
        if let Some(parent) = std::path::Path::new(path).parent() {
            if !parent.as_os_str().is_empty() {
                create_dir_all(parent)?;
            }
        }
        std::fs::write(path, json)
            .with_context(|| format!("could not write the JSON report to {path}"))?;
    }
    Ok(())
}

fn runs_log_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".ldost").join("runs.log")
}

fn append_run(line: &str) -> Result<()> {
    let path = runs_log_path();
    if let Some(parent) = path.parent() {
        create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

pub fn log_run_start(target: &Target, cfg: &Config) -> Result<()> {
    append_run(&format!(
        "{} start target={} mode={} duration={:?}",
        humantime::format_rfc3339(SystemTime::now()),
        target.url,
        cfg.mode_label(),
        cfg.duration
    ))
}

pub fn log_run_end(target: &Target, summary: &Summary) -> Result<()> {
    append_run(&format!(
        "{} end   target={} rps={:.1} p50={:.2}ms p99={:.2}ms errors={}",
        humantime::format_rfc3339(SystemTime::now()),
        target.url,
        summary.rps,
        summary.latency_ms.p50,
        summary.latency_ms.p99,
        summary.transport_errors
    ))
}
