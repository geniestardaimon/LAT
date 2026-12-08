use std::fs::create_dir_all;
use std::io::Write as _;
use std::path::PathBuf;
use std::time::SystemTime;

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::engine::Config;
use crate::guard::Target;
use crate::metrics::Summary;

pub fn print_text(target: &Target, cfg: &Config, summary: &Summary) {
    let latency = &summary.latency_ms;
    let ttfb = &summary.ttfb_ms;

    println!();
    println!(
        "LAT {} - authorized load analysis",
        env!("CARGO_PKG_VERSION")
    );
    println!("target      {}", redact_url(target.url.as_str()));
    println!("mode        {}", cfg.mode_label());
    println!("manifest    {}", &manifest(target, cfg).config_sha256[..12]);
    println!("elapsed     {:.2}s", summary.elapsed_s);
    println!();
    println!(
        "requests    {} attempted, {} completed, {} ok",
        summary.attempted, summary.completed, summary.ok
    );
    println!("errors      {} transport/timeout", summary.transport_errors);
    if summary.http_errors > 0 || summary.server_errors > 0 {
        println!(
            "http        {} errors, {} server (>=500)",
            summary.http_errors, summary.server_errors
        );
    }
    println!(
        "error rate  {:.2}% (transport {:.2}%, http {:.2}%)",
        summary.error_rate_percent(),
        summary.transport_error_rate_percent(),
        summary.http_error_rate_percent()
    );
    if summary.checks_failed > 0 {
        println!(
            "checks      {} failed ({:.2}%)",
            summary.checks_failed,
            summary.check_failure_rate_percent()
        );
    }
    if summary.capture_errors > 0 {
        println!("captures    {} failed", summary.capture_errors);
    }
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
    if summary.corrected_ms.p50 > 0.0 {
        let corrected = &summary.corrected_ms;
        println!(
            "corrected   p50 {:.2}  p90 {:.2}  p99 {:.2}  p99.9 {:.2}",
            corrected.p50, corrected.p90, corrected.p99, corrected.p999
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
    if !summary.steps.is_empty() {
        println!();
        println!(
            "steps       {:>8} {:>7} {:>7} {:>8} {:>8}  name",
            "reqs", "errs", "rps", "p50", "p99"
        );
        for step in &summary.steps {
            println!(
                "            {:>8} {:>7} {:>7.1} {:>8.2} {:>8.2}  {}",
                step.completed,
                step.errors,
                step.rps,
                step.latency_ms.p50,
                step.latency_ms.p99,
                sanitize(&step.name)
            );
        }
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

/// Strip control characters (C0, DEL, C1) from text that is printed to a
/// terminal or written into a log line. Newlines and tabs are stripped too:
/// one scenario name must never be able to forge a second log record or
/// overwrite the terminal line.
pub fn sanitize(raw: &str) -> String {
    raw.chars().filter(|ch| !is_control(*ch)).collect()
}

fn is_control(ch: char) -> bool {
    let code = ch as u32;
    code < 0x20 || (0x7f..=0x9f).contains(&code)
}

/// Strip the query string, fragment and userinfo from a URL before logging it.
pub fn redact_url(raw: &str) -> String {
    match url::Url::parse(raw) {
        Ok(mut parsed) => {
            if parsed.query().is_some() {
                parsed.set_query(Some("<redacted>"));
            }
            if let Some(segments) = parsed.path_segments() {
                let mut redact_next = false;
                let mut cleaned = Vec::new();
                let mut changed = false;
                for segment in segments {
                    let lower = segment.to_ascii_lowercase();
                    let marker = matches!(
                        lower.as_str(),
                        "key" | "token" | "secret" | "password" | "signature" | "auth" | "apikey"
                    );
                    let sensitive = redact_next || looks_like_secret(segment);
                    redact_next = marker;
                    if sensitive {
                        cleaned.push("<redacted>".to_owned());
                        changed = true;
                    } else {
                        cleaned.push(segment.to_owned());
                    }
                }
                if changed {
                    parsed.set_path(&format!("/{}", cleaned.join("/")));
                }
            }
            parsed.set_fragment(None);
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.to_string()
        }
        Err(_) => sanitize(raw),
    }
}

fn looks_like_secret(segment: &str) -> bool {
    let long = segment.len() >= 24
        && segment
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        && segment.chars().any(|ch| ch.is_ascii_digit())
        && segment.chars().any(|ch| ch.is_ascii_alphabetic());
    let prefixed = segment.len() >= 16
        && ["sk_", "ghp_", "gho_", "AKIA", "xoxb-"]
            .iter()
            .any(|prefix| segment.starts_with(prefix));
    long || prefixed
}

#[derive(Serialize)]
struct JsonReport<'a> {
    tool: &'static str,
    version: &'static str,
    schema_version: u32,
    target: &'a str,
    mode: &'a str,
    started_unix: u64,
    manifest: Manifest,
    summary: &'a Summary,
}

#[derive(Debug, Clone, Serialize)]
pub struct Manifest {
    pub tool: &'static str,
    pub version: &'static str,
    pub config_sha256: String,
    pub started_unix: u64,
}

#[derive(Serialize)]
struct Fingerprint<'a> {
    target: &'a str,
    mode: String,
    method: String,
    duration_ms: u64,
    timeout_ms: u64,
    http2: bool,
    transport: String,
    poisson: bool,
    ws: bool,
    sse: bool,
    insecure: bool,
    ca_cert: bool,
    client_cert: bool,
    header_names: Vec<&'a str>,
    body_len: usize,
    scenario: Option<(String, usize)>,
    scenario_sha256: Option<String>,
    proxy: bool,
    auth: bool,
    cookie_jar: bool,
    pinned_addrs: usize,
    agents: usize,
    slo_bounds: Option<(f64, f64)>,
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

pub fn manifest(target: &Target, cfg: &Config) -> Manifest {
    // Query strings and fragments can carry secrets; artifacts keep only the
    // scheme, host and path.
    let public_target = redact_url(target.url.as_str());
    let fingerprint = Fingerprint {
        target: &public_target,
        mode: cfg.mode_label(),
        method: cfg.method.to_string(),
        duration_ms: cfg.duration.as_millis().min(u64::MAX as u128) as u64,
        timeout_ms: cfg.timeout.as_millis().min(u64::MAX as u128) as u64,
        http2: cfg.http2_only,
        transport: format!("{:?}", cfg.transport),
        poisson: cfg.poisson,
        ws: cfg.ws,
        sse: cfg.sse,
        insecure: cfg.tls.insecure,
        ca_cert: cfg.tls.ca_cert.is_some(),
        client_cert: cfg.tls.client_cert.is_some(),
        header_names: cfg.headers.iter().map(|(name, _)| name.as_str()).collect(),
        body_len: cfg.body.len(),
        scenario: cfg
            .plan
            .as_ref()
            .map(|plan| (sanitize(&plan.name), plan.steps.len())),
        scenario_sha256: cfg.plan.as_ref().map(|plan| {
            let mut digest = Sha256::new();
            digest.update(plan.name.as_bytes());
            for step in &plan.steps {
                digest.update(b"\0");
                digest.update(step.name.as_bytes());
                digest.update(b"\0");
                digest.update(step.method.to_string().as_bytes());
                digest.update(b"\0");
                digest.update(step.uri.as_bytes());
                digest.update(b"\0");
                digest.update(step.body.as_bytes());
                for (name, value) in &step.headers {
                    digest.update(name.as_bytes());
                    digest.update(b":");
                    digest.update(value.as_bytes());
                }
            }
            let digest = digest.finalize();
            digest.iter().map(|byte| format!("{byte:02x}")).collect()
        }),
        proxy: cfg.proxy.is_some(),
        auth: cfg.auth.is_some(),
        cookie_jar: cfg.cookies.is_some(),
        pinned_addrs: cfg.pinned.len(),
        agents: cfg.agents.len(),
        slo_bounds: cfg.slo.as_ref().map(|slo| (slo.min, slo.max)),
    };
    let bytes = serde_json::to_vec(&fingerprint).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let config_sha256 = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    Manifest {
        tool: "lat",
        version: env!("CARGO_PKG_VERSION"),
        config_sha256,
        started_unix: cfg.started_unix,
    }
}

pub fn write_json(path: &str, target: &Target, cfg: &Config, summary: &Summary) -> Result<()> {
    let mode = cfg.mode_label();
    let manifest = manifest(target, cfg);
    // The top-level target is as public as the manifest; query strings and
    // fragments can carry API keys, so both use the same redaction.
    let public_target = redact_url(target.url.as_str());
    let report = JsonReport {
        tool: "lat",
        version: env!("CARGO_PKG_VERSION"),
        schema_version: 1,
        target: &public_target,
        mode: &mode,
        started_unix: manifest.started_unix,
        manifest,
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
        crate::paths::write_private(std::path::Path::new(path), json.as_bytes())
            .with_context(|| format!("could not write the JSON report to {path}"))?;
    }
    Ok(())
}

pub fn write_junit(
    path: &str,
    summary: &Summary,
    global: &[String],
    per_step: &[(String, Vec<String>)],
) -> Result<()> {
    let mut cases = String::new();
    let mut failures = 0usize;
    let mut used_rules = vec![false; per_step.len()];
    for step in &summary.steps {
        let mut reasons: Vec<String> = Vec::new();
        if let Some(index) = per_step
            .iter()
            .enumerate()
            .position(|(index, (name, _))| !used_rules[index] && name == &step.name)
        {
            used_rules[index] = true;
            reasons = per_step[index].1.clone();
        }
        let case_time = step.latency_ms.p50 / 1000.0;
        if step.checks_failed > 0 {
            reasons.push(format!("{} check failures", step.checks_failed));
        }
        if step.errors > 0 {
            reasons.push(format!("{} transport/timeout errors", step.errors));
        }
        if reasons.is_empty() {
            cases.push_str(&format!(
                "    <testcase classname=\"step\" name=\"{}\" time=\"{:.3}\"/>\n",
                esc(&sanitize(&step.name)),
                case_time
            ));
        } else {
            failures += 1;
            let message = esc(&reasons.join("; "));
            let body = reasons.join("\n");
            cases.push_str(&format!(
                "    <testcase classname=\"step\" name=\"{}\" time=\"{:.3}\">\n      <failure message=\"{message}\">{}</failure>\n    </testcase>\n",
                esc(&sanitize(&step.name)),
                case_time,
                esc(&body)
            ));
        }
    }

    let threshold_failed = !global.is_empty();
    if threshold_failed {
        failures += 1;
        let message = esc(&global.join("; "));
        cases.push_str(&format!(
            "    <testcase classname=\"thresholds\" name=\"thresholds\" time=\"{:.3}\">\n      <failure message=\"{message}\">{}</failure>\n    </testcase>\n",
            summary.elapsed_s,
            esc(&global.join("\n"))
        ));
    } else {
        cases.push_str(&format!(
            "    <testcase classname=\"thresholds\" name=\"thresholds\" time=\"{:.3}\"/>\n",
            summary.elapsed_s
        ));
    }

    // A CI job must not be green when every request failed at the transport
    // level but no --fail-on gate was supplied.
    if summary.transport_errors > 0 {
        failures += 1;
        cases.push_str(&format!(
            "    <testcase classname=\"transport\" name=\"transport\" time=\"{:.3}\">\n      <failure message=\"{} transport/timeout errors\">pure transport failures are never a passing result</failure>\n    </testcase>\n",
            summary.elapsed_s, summary.transport_errors
        ));
    } else {
        cases.push_str(&format!(
            "    <testcase classname=\"transport\" name=\"transport\" time=\"{:.3}\"/>\n",
            summary.elapsed_s
        ));
    }

    let tests = summary.steps.len() + 2;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"lat\" tests=\"{tests}\" failures=\"{failures}\" time=\"{:.3}\">\n  <testsuite name=\"lat\" tests=\"{tests}\" failures=\"{failures}\" errors=\"0\" time=\"{:.3}\">\n{cases}  </testsuite>\n</testsuites>\n",
        summary.elapsed_s, summary.elapsed_s
    );
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            create_dir_all(parent)?;
        }
    }
    crate::paths::write_private(std::path::Path::new(path), xml.as_bytes())
        .with_context(|| format!("could not write the JUnit report to {path}"))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub tool: String,
    pub version: String,
    pub rps: f64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub p999: f64,
    pub error_rate: f64,
    pub server_error_rate: f64,
    pub completed: f64,
    pub check_rate: f64,
}

pub fn read_snapshot(path: &str) -> Result<Snapshot> {
    use crate::limits::MAX_REPORT_BYTES;
    let raw = crate::paths::read_limited(std::path::Path::new(path), MAX_REPORT_BYTES)
        .with_context(|| format!("could not read the report {path}"))?;
    let value: serde_json::Value =
        serde_json::from_str(&raw).with_context(|| format!("report {path} is not valid JSON"))?;
    let tool = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .with_context(|| format!("report {path} has no tool field"))?
        .to_owned();
    if tool != "lat" {
        anyhow::bail!("{path} is not a LAT report (tool is '{tool}')");
    }
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .filter(|version| !version.is_empty())
        .with_context(|| format!("report {path} has no version field"))?
        .to_owned();
    let summary = value
        .get("summary")
        .and_then(serde_json::Value::as_object)
        .with_context(|| format!("report {path} has no summary object"))?;
    let number = |key: &str| {
        summary
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
            .with_context(|| format!("report {path} has no numeric summary.{key}"))
    };
    let nested = |outer: &str, inner: &str| {
        summary
            .get(outer)
            .and_then(|value| value.get(inner))
            .and_then(serde_json::Value::as_f64)
            .filter(|value| value.is_finite())
    };
    let attempted = number("attempted")?.max(0.0);
    let completed = number("completed")?.max(0.0);
    let p99 = nested("latency_ms", "p99")
        .with_context(|| format!("report {path} has no latency_ms.p99 percentile"))?;
    let error_rate = match number("error_rate") {
        Ok(value) => value,
        Err(_) => {
            let errors =
                number("transport_errors").unwrap_or(0.0) + number("http_errors").unwrap_or(0.0);
            if attempted > 0.0 {
                errors * 100.0 / attempted
            } else {
                0.0
            }
        }
    };
    let server_error_rate = {
        let errors = number("server_errors").unwrap_or(0.0);
        if attempted > 0.0 {
            errors * 100.0 / attempted
        } else {
            0.0
        }
    };
    let check_rate = {
        let checks = number("checks_failed").unwrap_or(0.0);
        if completed > 0.0 {
            checks * 100.0 / completed
        } else {
            0.0
        }
    };
    Ok(Snapshot {
        tool,
        version,
        rps: number("rps")?.max(0.0),
        p50: nested("latency_ms", "p50").unwrap_or(0.0),
        p90: nested("latency_ms", "p90").unwrap_or(0.0),
        p99,
        p999: nested("latency_ms", "p99_9")
            .or_else(|| nested("latency_ms", "p999"))
            .unwrap_or(0.0),
        error_rate,
        server_error_rate,
        completed,
        check_rate,
    })
}

pub fn compare_reports(base: &str, current: &str, tolerance: f64) -> Result<(Vec<String>, bool)> {
    if !tolerance.is_finite() || tolerance < 0.0 {
        anyhow::bail!("--tolerance must be a finite, non-negative percentage");
    }
    let old = read_snapshot(base)?;
    let new = read_snapshot(current)?;
    let mut lines = vec![format!(
        "compare     {base} ({} {}) -> {current} ({} {})",
        old.tool, old.version, new.tool, new.version
    )];
    let mut regressed = false;
    let mut row = |label: &str, before: f64, after: f64, unit: &str, worse_is_higher: bool| {
        let change = if before.abs() < f64::EPSILON {
            if after.abs() < f64::EPSILON {
                0.0
            } else {
                f64::INFINITY
            }
        } else {
            (after - before) / before * 100.0
        };
        // A zero baseline has no percentage change. Decide from direction:
        // for latency-like metrics any increase is bad; for throughput-like
        // metrics only a decrease is bad. This also keeps rps=0 -> rps=50 from
        // being reported as a regression.
        let bad = if !change.is_finite() {
            if worse_is_higher {
                after > before
            } else {
                after < before
            }
        } else if worse_is_higher {
            change > tolerance
        } else {
            change < -tolerance
        };
        if bad {
            regressed = true;
        }
        lines.push(format!(
            "{label:<12}{before:>10.3}{unit} -> {after:>10.3}{unit}  {:>7}  {}",
            if change.is_finite() {
                format!("{change:+.1}%")
            } else {
                "n/a".to_owned()
            },
            if bad { "REGRESSION" } else { "ok" }
        ));
    };
    row("rps", old.rps, new.rps, "", false);
    row("p50", old.p50, new.p50, "ms", true);
    row("p90", old.p90, new.p90, "ms", true);
    row("p99", old.p99, new.p99, "ms", true);
    row("p99.9", old.p999, new.p999, "ms", true);
    row("error-rate", old.error_rate, new.error_rate, "%", true);
    row(
        "server-err",
        old.server_error_rate,
        new.server_error_rate,
        "%",
        true,
    );
    row("completed", old.completed, new.completed, "", false);
    row("check-rate", old.check_rate, new.check_rate, "%", true);
    lines.push(format!(
        "tolerance   {tolerance:.1}%  ({})",
        if regressed {
            "regression"
        } else {
            "within budget"
        }
    ));
    Ok((lines, regressed))
}

pub fn write_csv(path: &str, summary: &Summary) -> Result<()> {
    let mut csv = String::from(
        "second,completed,rps,errors,p50_ms,p99_ms,corrected_p50_ms,corrected_p99_ms\n",
    );
    for sample in &summary.timeline {
        csv.push_str(&format!(
            "{:.1},{},{:.1},{},{:.3},{:.3},{:.3},{:.3}\n",
            sample.second,
            sample.completed,
            sample.rps,
            sample.errors,
            sample.p50_ms,
            sample.p99_ms,
            sample.corrected_p50_ms,
            sample.corrected_p99_ms
        ));
    }

    if path == "-" {
        print!("{csv}");
        return Ok(());
    }
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            create_dir_all(parent)?;
        }
    }
    crate::paths::write_private(std::path::Path::new(path), csv.as_bytes())
        .with_context(|| format!("could not write the CSV timeline to {path}"))
}

fn esc(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            ch if is_control(ch) => out.push_str(&format!("&#x{:02x};", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

const HTML_STYLE: &str = r#"
body { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; margin: 2rem auto; max-width: 1100px; padding: 0 1rem; color: #1d2129; background: #fafbfc; }
h1 { font-size: 1.4rem; margin-bottom: .2rem; }
h2 { font-size: 1rem; margin-top: 2rem; border-bottom: 1px solid #d0d7de; padding-bottom: .3rem; }
.muted { color: #57606a; }
.cards { display: flex; flex-wrap: wrap; gap: .8rem; margin-top: 1rem; }
.card { background: #fff; border: 1px solid #d0d7de; border-radius: 6px; padding: .8rem 1rem; min-width: 140px; }
.card .value { font-size: 1.5rem; font-weight: 600; }
table { border-collapse: collapse; width: 100%; margin-top: .6rem; background: #fff; }
th, td { border: 1px solid #d0d7de; padding: .35rem .55rem; text-align: right; }
th:last-child, td:last-child { text-align: left; }
thead th { background: #f6f8fa; }
.bad { color: #cf222e; }
footer { margin-top: 2rem; font-size: .8rem; color: #57606a; }
"#;

pub fn write_html(path: &str, target: &Target, cfg: &Config, summary: &Summary) -> Result<()> {
    let manifest = manifest(target, cfg);
    let latency = &summary.latency_ms;
    let ttfb = &summary.ttfb_ms;
    let corrected = &summary.corrected_ms;

    let mut html = String::with_capacity(16 * 1024);
    html.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str(&format!(
        "<title>LAT report - {}</title>\n<style>{HTML_STYLE}</style>\n</head>\n<body>\n",
        esc(&redact_url(target.url.as_str()))
    ));
    html.push_str(&format!(
        "<h1>LAT {} - authorized load analysis</h1>\n",
        env!("CARGO_PKG_VERSION")
    ));
    html.push_str(&format!(
        "<p class=\"muted\">{} &middot; {} &middot; {} &middot; manifest {}</p>\n",
        esc(&redact_url(target.url.as_str())),
        esc(&cfg.mode_label()),
        esc(cfg.protocol_label()),
        &manifest.config_sha256[..12]
    ));

    html.push_str("<div class=\"cards\">\n");
    for (label, value) in [
        ("requests", summary.completed.to_string()),
        ("rate", format!("{:.1} req/s", summary.rps)),
        ("errors", summary.transport_errors.to_string()),
        ("http errors", summary.http_errors.to_string()),
        ("server errors", summary.server_errors.to_string()),
        ("p50", format!("{:.2} ms", latency.p50)),
        ("p99", format!("{:.2} ms", latency.p99)),
        ("p99.9", format!("{:.2} ms", latency.p999)),
        (
            "throughput",
            format!("{:.2} MiB/s", summary.throughput_mib_s),
        ),
        ("elapsed", format!("{:.2} s", summary.elapsed_s)),
    ] {
        html.push_str(&format!(
            "<div class=\"card\"><div class=\"muted\">{label}</div><div class=\"value\">{value}</div></div>\n"
        ));
    }
    html.push_str("</div>\n");

    html.push_str("<h2>Latency</h2>\n<table>\n<thead><tr><th>series</th><th>p50</th><th>p90</th><th>p99</th><th>p99.9</th><th>min</th><th>mean</th><th>max</th></tr></thead>\n<tbody>\n");
    for (label, series) in [("total", latency), ("ttfb", ttfb), ("corrected", corrected)] {
        html.push_str(&format!(
            "<tr><td>{label}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td></tr>\n",
            series.p50, series.p90, series.p99, series.p999, series.min, series.mean, series.max
        ));
    }
    html.push_str("</tbody>\n</table>\n");

    if !summary.status_codes.is_empty() {
        html.push_str("<h2>Status codes</h2>\n<table>\n<thead><tr><th>code</th><th>count</th></tr></thead>\n<tbody>\n");
        for (code, count) in &summary.status_codes {
            html.push_str(&format!(
                "<tr><td>{}</td><td>{count}</td></tr>\n",
                esc(code)
            ));
        }
        html.push_str("</tbody>\n</table>\n");
    }

    if !summary.steps.is_empty() {
        html.push_str("<h2>Steps</h2>\n<table>\n<thead><tr><th>requests</th><th>errors</th><th>rps</th><th>p50</th><th>p99</th><th>step</th></tr></thead>\n<tbody>\n");
        for step in &summary.steps {
            html.push_str(&format!(
                "<tr><td>{}</td><td>{}</td><td>{:.1}</td><td>{:.2}</td><td>{:.2}</td><td>{}</td></tr>\n",
                step.completed,
                step.errors,
                step.rps,
                step.latency_ms.p50,
                step.latency_ms.p99,
                esc(&sanitize(&step.name))
            ));
        }
        html.push_str("</tbody>\n</table>\n");
    }

    if !summary.timeline.is_empty() {
        html.push_str("<h2>Timeline</h2>\n<table>\n<thead><tr><th>second</th><th>rps</th><th>p50</th><th>p99</th><th>corrected p99</th><th>errors</th></tr></thead>\n<tbody>\n");
        for sample in summary.timeline.iter().take(5000) {
            html.push_str(&format!(
                "<tr><td>{:.1}</td><td>{:.1}</td><td>{:.2}</td><td>{:.2}</td><td>{:.2}</td><td>{}</td></tr>\n",
                sample.second,
                sample.rps,
                sample.p50_ms,
                sample.p99_ms,
                sample.corrected_p99_ms,
                sample.errors
            ));
        }
        html.push_str("</tbody>\n</table>\n");
        if summary.timeline.len() > 5000 {
            html.push_str(&format!(
                "<p class=\"truncated\">timeline truncated: showing the first 5,000 of {} rows</p>\n",
                summary.timeline.len()
            ));
        }
    }

    html.push_str(&format!(
        "<footer>LAT {} &middot; manifest {} &middot; generated from a single measured run. Percentiles are HDR histogram quantiles.</footer>\n</body>\n</html>\n",
        env!("CARGO_PKG_VERSION"),
        manifest.config_sha256
    ));

    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            create_dir_all(parent)?;
        }
    }
    crate::paths::write_private(std::path::Path::new(path), html.as_bytes())
        .with_context(|| format!("could not write the HTML report to {path}"))?;
    Ok(())
}

pub fn compare_baseline(path: &str, summary: &Summary) -> Result<Vec<String>> {
    use crate::limits::MAX_BASELINE_BYTES;
    let raw = crate::paths::read_limited(std::path::Path::new(path), MAX_BASELINE_BYTES)
        .with_context(|| format!("could not read the baseline {path}"))?;
    let value: serde_json::Value =
        serde_json::from_str(&raw).with_context(|| format!("baseline {path} is not valid JSON"))?;
    let base = value
        .get("summary")
        .ok_or_else(|| anyhow::anyhow!("baseline {path} has no summary object"))?;

    let number = |key: &str| base.get(key).and_then(serde_json::Value::as_f64);
    let nested = |outer: &str, inner: &str| {
        base.get(outer)
            .and_then(|value| value.get(inner))
            .and_then(serde_json::Value::as_f64)
    };
    let base_rps = number("rps").unwrap_or(0.0);
    let base_p50 = nested("latency_ms", "p50").unwrap_or(0.0);
    let base_p99 = nested("latency_ms", "p99").unwrap_or(0.0);
    let base_errors = number("transport_errors").unwrap_or(0.0);
    let base_http_errors = number("http_errors").unwrap_or(0.0);

    let delta = |now: f64, base: f64| {
        if base.abs() < f64::EPSILON {
            "n/a".to_owned()
        } else {
            format!("{:+.1}%", (now - base) / base * 100.0)
        }
    };

    let tool = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("baseline {path} has no tool field"))?;
    let version = value
        .get("version")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("baseline {path} has no version field"))?;

    Ok(vec![
        format!("baseline    {path} (tool {tool} {version})"),
        format!(
            "rps         {base_rps:.1} -> {:.1} ({})",
            summary.rps,
            delta(summary.rps, base_rps)
        ),
        format!(
            "p50 ms      {base_p50:.2} -> {:.2} ({})",
            summary.latency_ms.p50,
            delta(summary.latency_ms.p50, base_p50)
        ),
        format!(
            "p99 ms      {base_p99:.2} -> {:.2} ({})",
            summary.latency_ms.p99,
            delta(summary.latency_ms.p99, base_p99)
        ),
        format!(
            "errors      {base_errors:.0} -> {} ({:+.0})",
            summary.transport_errors,
            summary.transport_errors as f64 - base_errors
        ),
        format!(
            "http errors {base_http_errors:.0} -> {} ({:+.0})",
            summary.http_errors,
            summary.http_errors as f64 - base_http_errors
        ),
    ])
}

fn runs_log_path() -> PathBuf {
    crate::paths::data_dir().join("runs.log")
}

/// Rotated once the log passes this size so it cannot grow without bound.
use crate::limits::MAX_LOG_BYTES;

fn append_run(line: &str) -> Result<()> {
    let path = runs_log_path();
    if std::fs::metadata(&path)
        .map(|meta| meta.len() > MAX_LOG_BYTES)
        .unwrap_or(false)
    {
        let rotated = path.with_extension("log.1");
        std::fs::rename(&path, &rotated).ok();
    }
    let mut file = crate::paths::open_private_append(&path)?;
    writeln!(file, "{}", sanitize(line))?;
    Ok(())
}

pub fn log_run_start(target: &Target, cfg: &Config) -> Result<()> {
    append_run(&format!(
        "{} start target={} mode={} duration={:?}",
        crate::timefmt::format_rfc3339(SystemTime::now()),
        redact_url(target.url.as_str()),
        cfg.mode_label(),
        cfg.duration
    ))
}

pub fn log_run_end(target: &Target, summary: &Summary) -> Result<()> {
    append_run(&format!(
        "{} end   target={} rps={:.1} p50={:.2}ms p99={:.2}ms errors={}",
        crate::timefmt::format_rfc3339(SystemTime::now()),
        redact_url(target.url.as_str()),
        summary.rps,
        summary.latency_ms.p50,
        summary.latency_ms.p99,
        summary.transport_errors
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_report(tag: &str, body: &str) -> String {
        let mut path = std::env::temp_dir();
        path.push(format!("lat-report-{}-{tag}.json", std::process::id()));
        std::fs::write(&path, body).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn sample_report(rps: f64, p99: f64) -> String {
        format!(
            r#"{{"tool":"lat","version":"3.1.0","summary":{{"attempted":10,"completed":10,"rps":{rps},"server_errors":0,"checks_failed":0,"transport_errors":0,"http_errors":0,"latency_ms":{{"p50":1.0,"p90":1.5,"p99":{p99},"p99_9":3.0}}}}}}"#
        )
    }

    #[test]
    fn sanitize_strips_line_breaks_and_tabs() {
        assert_eq!(
            sanitize("step\nfake 2026 end\ttarget=x\r"),
            "stepfake 2026 endtarget=x"
        );
    }

    #[test]
    fn redacts_secret_path_segments() {
        let redacted = redact_url("https://example.test/key/SUPERSECRET/rest?token=abc");
        assert!(!redacted.contains("SUPERSECRET"));
        assert!(!redacted.contains("token=abc"));
        assert!(redacted.contains("redacted"));
    }

    #[test]
    fn zero_baseline_throughput_is_not_a_regression() {
        let base = temp_report("base", &sample_report(0.0, 2.0));
        let current = temp_report("current", &sample_report(50.0, 2.0));
        let (_, regressed) = compare_reports(&base, &current, 5.0).unwrap();
        assert!(!regressed, "0 -> 50 rps must not be a regression");
    }

    #[test]
    fn tolerance_covers_small_latency_changes() {
        let base = temp_report("base2", &sample_report(50.0, 2.0));
        let current = temp_report("current2", &sample_report(50.0, 2.05));
        let (_, regressed) = compare_reports(&base, &current, 10.0).unwrap();
        assert!(!regressed);
        assert!(compare_reports(&base, &current, f64::NAN).is_err());
    }

    #[test]
    fn rejects_a_foreign_report() {
        let path = temp_report("foreign", r#"{"tool":"other","version":"1"}"#);
        assert!(read_snapshot(&path).is_err());
    }

    #[test]
    fn html_escapes_user_controlled_text() {
        let escaped = esc("<script>alert('x')</script> & \"q\"");
        assert!(!escaped.contains("<script>"));
        assert!(escaped.contains("&lt;script&gt;"));
        assert!(escaped.contains("&#39;"));
        assert!(escaped.contains("&amp;"));
    }

    #[test]
    fn baseline_comparison_reports_deltas() {
        let dir = std::env::temp_dir().join(format!("lat-baseline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("baseline.json");
        let raw = serde_json::json!({
            "tool": "lat",
            "version": "0.7.0",
            "summary": {
                "rps": 100.0,
                "transport_errors": 2,
                "latency_ms": { "p50": 1.0, "p99": 2.0 }
            }
        });
        std::fs::write(&path, raw.to_string()).unwrap();

        let mut summary = Summary::empty();
        summary.rps = 150.0;
        summary.transport_errors = 0;
        summary.latency_ms.p50 = 0.8;
        summary.latency_ms.p99 = 2.5;

        let lines = compare_baseline(path.to_str().unwrap(), &summary).unwrap();
        assert!(lines[1].contains("100.0 -> 150.0"));
        assert!(lines[1].contains("+50.0%"));
        assert!(lines[4].contains("2 -> 0"));
        std::fs::remove_dir_all(dir).ok();
    }
}
