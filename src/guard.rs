use std::io::{self, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use url::Url;

use crate::cli::Cli;

pub use crate::limits::MAX_CONCURRENCY;
pub use crate::limits::MAX_DURATION;
pub use crate::limits::MAX_RATE;
pub use crate::limits::MAX_TIMEOUT;
pub use crate::limits::MAX_WORKERS;

#[derive(Debug, Clone)]
pub struct Target {
    pub url: Url,
    pub host: String,
    pub is_local: bool,
    pub is_loopback: bool,
    pub addrs: Vec<SocketAddr>,
}

pub fn validate(raw: &str) -> Result<Target> {
    validate_with(raw, None)
}

pub fn validate_pinned(raw: &str, addrs: Vec<SocketAddr>) -> Result<Target> {
    validate_with(raw, Some(addrs))
}

fn validate_with(raw: &str, pinned: Option<Vec<SocketAddr>>) -> Result<Target> {
    let url = Url::parse(raw).with_context(|| format!("'{raw}' is not a valid URL"))?;
    match url.scheme() {
        "http" | "https" | "ws" | "wss" => {}
        other => bail!("unsupported scheme '{other}': only http, https, ws and wss are allowed"),
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("target URLs must not contain credentials; use --bearer or --basic");
    }
    let host = url
        .host_str()
        .with_context(|| format!("'{raw}' has no host"))?
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(80);

    validate_host(&host)?;
    let addrs = match pinned {
        Some(addrs) if !addrs.is_empty() => addrs,
        _ => resolve(&host, port),
    };
    if addrs.is_empty() {
        bail!("cannot resolve '{host}': refusing to run without a pinned address");
    }
    for addr in &addrs {
        match addr.ip() {
            IpAddr::V4(v4) => validate_v4(v4)?,
            IpAddr::V6(v6) => validate_v6(v6)?,
        }
    }
    let local = addrs.iter().filter(|addr| ip_is_local(addr.ip())).count();
    if local != 0 && local != addrs.len() {
        bail!("'{host}' resolves to both local and public addresses; refusing to run");
    }
    let is_local = host_is_local(&host, &addrs);
    let is_loopback = host_is_loopback(&host, &addrs);

    Ok(Target {
        url,
        host,
        is_local,
        is_loopback,
        addrs,
    })
}

/// Mutually exclusive flags, as one auditable table instead of scattered `if`s.
///
/// The third element is the guidance shown to the user.
const EXCLUSIVE: &[(&str, &str, &str)] = &[
    (
        "--transport fast",
        "--transport raw",
        "--fast and --raw are mutually exclusive",
    ),
    (
        "--transport fast",
        "--rate",
        "--fast runs in closed-loop mode only; drop --rate",
    ),
    (
        "--transport fast",
        "--scenario",
        "--fast does not support --scenario yet",
    ),
    (
        "--transport fast",
        "--proxy",
        "--fast does not support --proxy",
    ),
    (
        "--transport fast",
        "--http2",
        "--fast speaks HTTP/1.1 only; drop --http2/--no-http2",
    ),
    (
        "--transport fast",
        "--tls",
        "--fast is limited to plain http targets",
    ),
    (
        "--transport raw",
        "--ws",
        "--raw cannot be combined with --ws or --sse",
    ),
    (
        "--transport raw",
        "--sse",
        "--raw cannot be combined with --ws or --sse",
    ),
    (
        "--transport raw",
        "--rate",
        "--raw runs in closed-loop mode only; drop --rate",
    ),
    (
        "--transport raw",
        "--scenario",
        "--raw does not support --scenario",
    ),
    (
        "--transport raw",
        "--proxy",
        "--raw does not support --proxy",
    ),
    (
        "--transport raw",
        "--cookie-jar",
        "--raw cannot maintain a cookie jar",
    ),
    (
        "--transport raw",
        "--http2",
        "--raw speaks HTTP/1.1 only; drop --http2/--no-http2",
    ),
    (
        "--transport raw",
        "--tls",
        "--raw is limited to plain http targets",
    ),
    (
        "--ws",
        "--sse",
        "--ws and --sse are separate modes; pick one",
    ),
    (
        "--ws",
        "--rate",
        "--ws runs in closed-loop mode only; drop --rate",
    ),
    ("--ws", "--scenario", "--ws does not take scenario steps"),
    (
        "--sse",
        "--rate",
        "--sse runs in closed-loop mode only; drop --rate",
    ),
    ("--sse", "--scenario", "--sse does not take scenario steps"),
    (
        "--slo",
        "--transport raw",
        "--slo cannot be combined with --raw",
    ),
    (
        "--agents",
        "--rate",
        "--agents runs closed-loop; drop --rate",
    ),
    (
        "--agents",
        "--scenario",
        "--agents does not support --scenario",
    ),
    (
        "--agents",
        "--transport raw",
        "--agents cannot be combined with --raw, --ws or --sse",
    ),
    (
        "--agents",
        "--ws",
        "--agents cannot be combined with --raw, --ws or --sse",
    ),
    (
        "--agents",
        "--sse",
        "--agents cannot be combined with --raw, --ws or --sse",
    ),
    (
        "--agents",
        "--shards",
        "--agents distributes the run; drop --shards",
    ),
    (
        "--agents",
        "--prometheus",
        "--agents keeps metrics on the agents; drop --prometheus",
    ),
    (
        "--agents",
        "--ndjson",
        "--agents cannot stream per-process NDJSON; drop --ndjson",
    ),
    (
        "--agents",
        "--slo",
        "--agents does not support adaptive rate control",
    ),
];

/// The flags that are switched on for this invocation.
pub fn active_flags(cli: &Cli) -> Vec<&'static str> {
    let mut active = Vec::new();
    let mut push = |name: &'static str, on: bool| {
        if on {
            active.push(name);
        }
    };
    push(
        "--transport fast",
        cli.transport == crate::cli::Transport::Fast,
    );
    push(
        "--transport raw",
        cli.transport == crate::cli::Transport::Raw,
    );
    push("--ws", cli.ws);
    push("--sse", cli.sse);
    push("--rate", cli.rate.is_some());
    push("--scenario", cli.scenario.is_some());
    push("--proxy", cli.proxy.is_some());
    push("--cookie-jar", cli.cookie_jar);
    push("--http2", cli.http2 || cli.no_http2);
    push(
        "--tls",
        cli.insecure
            || cli.ca_cert.is_some()
            || cli.client_cert.is_some()
            || cli.client_key.is_some(),
    );
    push("--slo", cli.slo.is_some());
    push("--agents", cli.agents.is_some());
    push("--shards", cli.shards > 1);
    push("--prometheus", cli.prometheus.is_some());
    active
}

fn check_exclusive(cli: &Cli) -> Result<()> {
    let active = active_flags(cli);
    for (left, right, message) in EXCLUSIVE {
        if active.contains(left) && active.contains(right) {
            bail!("{message}");
        }
    }
    Ok(())
}

pub fn enforce_caps(cli: &Cli) -> Result<()> {
    if cli.concurrency == 0 {
        bail!("-c/--concurrency must be at least 1");
    }
    if cli.workers == 0 {
        bail!("--workers must be at least 1");
    }
    if cli.rate.is_none() && cli.workers != 64 {
        bail!("--workers only applies to open-loop runs; add -r/--rate or drop --workers");
    }
    if !cli.ws && cli.ws_message != "ping" {
        bail!("--ws-message requires --ws");
    }
    if cli.junit.as_deref() == Some("-") {
        bail!("--junit needs a file path; '-' is not supported (only --json streams to stdout)");
    }
    if cli.html.as_deref() == Some("-") {
        bail!("--html needs a file path; '-' is not supported (only --json streams to stdout)");
    }
    if cli.slo.is_none() {
        if cli.rate_min.is_some() {
            bail!("--rate-min requires --slo");
        }
        if cli.rate_max.is_some() {
            bail!("--rate-max requires --slo");
        }
    }
    if cli.duration.is_zero() {
        bail!("duration must be greater than zero");
    }
    if let Some(rate) = cli.rate {
        if rate == 0 {
            bail!("rate must be greater than zero");
        }
    }
    if cli.timeout == 0 {
        bail!("timeout must be at least 1 second");
    }
    if Duration::from_secs(cli.timeout) > MAX_TIMEOUT {
        bail!("timeout must be at most {} seconds", MAX_TIMEOUT.as_secs());
    }
    check_exclusive(cli)?;
    if cli.poisson && cli.rate.is_none() {
        bail!("--poisson requires -r/--rate (closed-loop runs have no scheduled arrivals)");
    }
    let scheme = cli
        .target
        .as_deref()
        .unwrap_or_default()
        .split("://")
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let websocket = scheme == "ws" || scheme == "wss";
    if cli.ws && !websocket {
        bail!("--ws needs a ws:// or wss:// target");
    }
    if websocket && !cli.ws {
        bail!("ws:// targets require --ws");
    }
    if cli.ws && cli.proxy.is_some() {
        bail!("--ws does not support --proxy");
    }
    if cli.ws && cli.cookie_jar {
        bail!("--ws does not support --cookie-jar");
    }
    if cli.sse && websocket {
        bail!("--sse needs an http:// or https:// target");
    }
    if cli.slo.is_some() {
        if cli.rate.is_none() {
            bail!("--slo requires -r/--rate as the starting point");
        }
        if cli.rate_min.is_some_and(|min| min <= 0.0) {
            bail!("--rate-min must be greater than zero");
        }
        if let (Some(min), Some(max)) = (cli.rate_min, cli.rate_max) {
            if max <= min {
                bail!("--rate-max must be greater than --rate-min");
            }
        }
        if !cli.unlimited {
            if let Some(max) = cli.rate_max {
                if max > MAX_RATE as f64 {
                    bail!(
                        "--rate-max {max}/s exceeds the default ceiling of {MAX_RATE}/s; rerun with --unlimited to lift it"
                    );
                }
            }
        }
    }
    let agent_count = cli
        .agents
        .as_deref()
        .map(|raw| {
            raw.split(',')
                .filter(|item| !item.trim().is_empty())
                .count()
        })
        .unwrap_or(0);
    if agent_count > 0 {
        let tokens: Vec<&str> = cli
            .agent_token
            .as_deref()
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let env_token = std::env::var("LAT_AGENT_TOKEN")
            .ok()
            .filter(|token| !token.is_empty());
        if tokens.is_empty() && env_token.is_none() {
            bail!("--agents requires --agent-token (or LAT_AGENT_TOKEN)");
        }
        if tokens.len() > 1 && tokens.len() != agent_count {
            bail!(
                "give one --agent-token value or exactly one per agent ({agent_count} agents, {} tokens)",
                tokens.len()
            );
        }
        let fingerprints: Vec<&str> = cli
            .agent_fingerprint
            .as_deref()
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if fingerprints.is_empty() {
            bail!("--agents requires --agent-fingerprint (the agent prints it at startup)");
        }
        if fingerprints.len() > 1 && fingerprints.len() != agent_count {
            bail!(
                "give one --agent-fingerprint value or exactly one per agent ({agent_count} agents, {} fingerprints)",
                fingerprints.len()
            );
        }
        for fingerprint in fingerprints {
            if fingerprint.len() != 64 || !fingerprint.chars().all(|ch| ch.is_ascii_hexdigit()) {
                bail!("--agent-fingerprint must be 64 hex characters per agent");
            }
        }
        if !matches!(scheme.as_str(), "http" | "https") {
            bail!("--agents needs an http:// or https:// target");
        }
    } else if cli.agent_fingerprint.is_some() {
        bail!("--agent-fingerprint requires --agents");
    }
    if cli
        .prometheus_token
        .as_deref()
        .is_some_and(|token| token.is_empty())
    {
        bail!("--prometheus-token must not be empty");
    }
    if cli.shards == 0 {
        bail!("--shards must be at least 1");
    }
    if cli.shard_total.is_some_and(|total| total == 0) {
        bail!("--shard-total must be at least 1");
    }
    if cli.client_cert.is_some() != cli.client_key.is_some() {
        bail!("--client-cert and --client-key must be provided together");
    }
    if (cli.ws || cli.sse) && (cli.ndjson.is_some() || cli.prometheus.is_some()) {
        bail!("--ws and --sse write the terminal and JSON report only; drop --ndjson/--prometheus");
    }
    if cli.transport == crate::cli::Transport::Fast {
        if cli.cookie_jar {
            bail!("--transport fast does not support --cookie-jar");
        }
        if cli.prometheus.is_some() || cli.ndjson.is_some() {
            bail!("--transport fast writes the terminal and JSON report only; drop --prometheus/--ndjson");
        }
    }
    if cli.transport == crate::cli::Transport::Raw {
        if cli.rate.is_some() {
            bail!("--raw runs closed-loop; drop --rate");
        }
        if cli.scenario.is_some() {
            bail!("--raw does not support --scenario");
        }
        if cli.proxy.is_some() {
            bail!("--raw does not support --proxy");
        }
        if cli.cookie_jar {
            bail!("--raw does not support --cookie-jar");
        }
        if cli.http2 || cli.no_http2 {
            bail!("--raw speaks HTTP/1.1 only");
        }
        if cli.insecure || cli.ca_cert.is_some() || cli.client_cert.is_some() {
            bail!("--raw does not support TLS options");
        }
        if cli.prometheus.is_some()
            || cli.ndjson.is_some()
            || cli.csv.is_some()
            || cli.html.is_some()
        {
            bail!("--raw writes the terminal and JSON report only; drop --prometheus/--ndjson/--csv/--html");
        }
    }

    // The CSV and HTML reports are built from the sampler timeline, which only
    // the hyper transport fills. Refuse to write an empty timeline silently.
    if (cli.transport.is_handwritten() || cli.ws || cli.sse)
        && (cli.csv.is_some() || cli.html.is_some())
    {
        bail!(
            "--transport {} has no sampler timeline; drop --csv/--html or use the default transport",
            if cli.transport.is_handwritten() {
                "raw/fast"
            } else if cli.ws {
                "--ws"
            } else {
                "--sse"
            }
        );
    }

    if cli.assume_authorized && !cli.acknowledge_risk {
        bail!("--assume-authorized requires --acknowledge-risk");
    }
    if cli.proxy.is_some() && !cli.acknowledge_risk {
        bail!(
            "--proxy resolves the target itself, so address pinning and local/public classification do not apply; pass --acknowledge-risk to accept"
        );
    }
    if cli.prometheus.is_some() && cli.prometheus_token.is_none() {
        bail!(
            "--prometheus requires --prometheus-token so the metrics endpoint is not open to every local user"
        );
    }
    if cli.unlimited && !cli.acknowledge_risk {
        bail!("--unlimited removes the safety ceilings; pass --acknowledge-risk to accept");
    }
    if cli.unlimited && cli.assume_authorized {
        eprintln!(
            "warning: --unlimited with --assume-authorized removes the safety ceilings and the public-target confirmation"
        );
    }
    if cli.unlimited {
        eprintln!("warning: --unlimited removes the default safety ceilings");
        return Ok(());
    }

    if let Some(rate) = cli.rate {
        if rate > MAX_RATE {
            bail!(
                "rate {rate}/s exceeds the default ceiling of {MAX_RATE}/s; rerun with --unlimited to lift it"
            );
        }
    }
    if cli.concurrency > MAX_CONCURRENCY {
        bail!(
            "concurrency {} exceeds the default ceiling of {MAX_CONCURRENCY}; rerun with --unlimited",
            cli.concurrency
        );
    }
    if cli.workers > MAX_WORKERS {
        bail!(
            "workers {} exceeds the default ceiling of {MAX_WORKERS}; rerun with --unlimited",
            cli.workers
        );
    }
    if cli.duration > MAX_DURATION {
        bail!(
            "duration exceeds the default ceiling of {:?}; rerun with --unlimited",
            MAX_DURATION
        );
    }
    Ok(())
}

pub fn authorize(target: &Target, assume_authorized: bool) -> Result<()> {
    if target.is_loopback {
        return Ok(());
    }
    if assume_authorized {
        eprintln!(
            "lat: --assume-authorized set, proceeding against public host '{}'",
            target.host
        );
        return Ok(());
    }

    eprintln!();
    eprintln!("Target host '{}' is not a loopback address.", target.host);
    eprintln!(
        "Only continue if you own this system or hold written authorization to load-test it."
    );
    eprintln!("Unauthorized use is a denial-of-service attack and is illegal.");
    eprintln!();
    print!("Type the host name exactly ({}) to confirm: ", target.host);
    io::stdout().flush().ok();

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("could not read the confirmation")?;
    if line.trim() != target.host {
        bail!(
            "authorization not confirmed: '{}' was not typed back",
            target.host
        );
    }
    eprintln!("Authorization confirmed for '{}'.", target.host);
    Ok(())
}

fn validate_host(host: &str) -> Result<()> {
    let Some(ip) = parse_ip(host) else {
        return Ok(());
    };
    match ip {
        IpAddr::V4(v4) => validate_v4(v4)?,
        IpAddr::V6(v6) => validate_v6(v6)?,
    }
    Ok(())
}

fn validate_v4(ip: Ipv4Addr) -> Result<()> {
    if ip.is_unspecified() {
        bail!("refusing to target the unspecified address 0.0.0.0");
    }
    if ip.is_broadcast() {
        bail!("refusing to target the broadcast address 255.255.255.255");
    }
    if ip.is_multicast() {
        bail!("refusing to target a multicast address");
    }
    if ip.is_link_local() {
        bail!("refusing to target a link-local address");
    }
    Ok(())
}

fn validate_v6(ip: Ipv6Addr) -> Result<()> {
    if ip.is_unspecified() {
        bail!("refusing to target the unspecified address ::");
    }
    if ip.is_multicast() {
        bail!("refusing to target a multicast address");
    }
    if is_link_local_v6(ip) {
        bail!("refusing to target a link-local address");
    }
    Ok(())
}

fn parse_ip(host: &str) -> Option<IpAddr> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.parse::<IpAddr>().ok()
}

fn resolve(host: &str, port: u16) -> Vec<SocketAddr> {
    if let Some(ip) = parse_ip(host) {
        return vec![SocketAddr::new(ip, port)];
    }
    let lower = host.to_ascii_lowercase();
    (lower.as_str(), port)
        .to_socket_addrs()
        .map(|iter| iter.collect())
        .unwrap_or_default()
}

fn host_is_local(host: &str, addrs: &[SocketAddr]) -> bool {
    if let Some(ip) = parse_ip(host) {
        return ip_is_local(ip);
    }

    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }

    !addrs.is_empty() && addrs.iter().all(|addr| ip_is_local(addr.ip()))
}

fn ip_is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| ip_is_local(IpAddr::V4(v4)))
                || is_unique_local_v6(v6)
                || is_link_local_v6(v6)
        }
    }
}

fn host_is_loopback(host: &str, addrs: &[SocketAddr]) -> bool {
    if let Some(ip) = parse_ip(host) {
        return ip_is_loopback(ip);
    }

    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }

    !addrs.is_empty() && addrs.iter().all(|addr| ip_is_loopback(addr.ip()))
}

fn ip_is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

fn is_unique_local_v6(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xfe00) == 0xfc00
}

fn is_link_local_v6(ip: Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn caps(args: &[&str]) -> Result<()> {
        let mut full = vec!["lat", "http://127.0.0.1/"];
        full.extend_from_slice(args);
        let cli = Cli::try_parse_from(full)?;
        enforce_caps(&cli)
    }

    #[test]
    fn rejects_zero_and_misplaced_limits() {
        assert!(caps(&["-c", "0"]).is_err());
        assert!(caps(&["--workers", "0", "-r", "10"]).is_err());
        assert!(caps(&["--workers", "8"]).is_err());
        assert!(caps(&["--ws-message", "hi"]).is_err());
        assert!(caps(&["--rate-min", "10"]).is_err());
        assert!(caps(&["--rate-max", "10"]).is_err());
        assert!(caps(&["--junit", "-"]).is_err());
        assert!(caps(&["--html", "-"]).is_err());
    }

    #[test]
    fn rejects_empty_tokens() {
        let agents = Cli::try_parse_from([
            "lat",
            "http://127.0.0.1/",
            "--agents",
            "127.0.0.1:1",
            "--agent-token",
            "",
        ])
        .unwrap();
        assert!(enforce_caps(&agents).is_err());
        let metrics = Cli::try_parse_from([
            "lat",
            "http://127.0.0.1/",
            "--prometheus",
            "127.0.0.1:9090",
            "--prometheus-token",
            "",
        ])
        .unwrap();
        assert!(enforce_caps(&metrics).is_err());
    }

    #[test]
    fn refuses_unresolvable_and_unsafe_hosts() {
        assert!(validate("http://lat-does-not-exist.invalid/").is_err());
        assert!(validate("http://0.0.0.0/").is_err());
        assert!(validate("http://255.255.255.255/").is_err());
    }

    #[test]
    fn every_exclusive_rule_is_reachable() {
        let names: Vec<&str> = EXCLUSIVE.iter().flat_map(|(a, b, _)| [*a, *b]).collect();
        for name in &names {
            assert!(
                matches!(
                    *name,
                    "--transport fast"
                        | "--transport raw"
                        | "--ws"
                        | "--sse"
                        | "--rate"
                        | "--scenario"
                        | "--proxy"
                        | "--cookie-jar"
                        | "--http2"
                        | "--tls"
                        | "--slo"
                        | "--agents"
                        | "--shards"
                        | "--prometheus"
                        | "--ndjson"
                ),
                "unknown flag in the conflict table: {name}"
            );
        }
        let mut cli =
            Cli::parse_from(["lat", "http://127.0.0.1/", "--transport", "raw", "-r", "10"]);
        assert!(enforce_caps(&cli).is_err());
        cli.transport = crate::cli::Transport::Hyper;
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn slo_cannot_lift_the_rate_ceiling() {
        let cli = Cli::try_parse_from([
            "lat",
            "http://127.0.0.1/",
            "-r",
            "1000",
            "--slo",
            "p99=100ms",
            "--rate-max",
            "5000",
        ])
        .unwrap();
        assert!(enforce_caps(&cli).is_err());
    }

    #[test]
    fn loopback_is_local() {
        assert!(validate("http://127.0.0.1:8080/").unwrap().is_local);
        assert!(validate("http://[::1]:8080/").unwrap().is_local);
        assert!(validate("http://127.0.0.1:8080/").unwrap().is_loopback);
        assert!(validate("http://[::1]:8080/").unwrap().is_loopback);
        assert!(
            validate("http://[::ffff:127.0.0.1]:8080/")
                .unwrap()
                .is_loopback
        );
    }

    #[test]
    fn private_ranges_are_local_but_not_loopback() {
        assert!(validate("http://10.1.2.3/").unwrap().is_local);
        assert!(validate("http://192.168.1.10/").unwrap().is_local);
        assert!(validate("http://172.16.5.4/").unwrap().is_local);
        assert!(!validate("http://10.1.2.3/").unwrap().is_loopback);
        assert!(!validate("http://192.168.1.10/").unwrap().is_loopback);
        assert!(!validate("http://172.16.5.4/").unwrap().is_loopback);
        assert!(validate("http://localhost:3000/").unwrap().is_loopback);
    }

    #[test]
    fn public_ip_is_not_local() {
        assert!(!validate("http://8.8.8.8/").unwrap().is_local);
        assert!(!validate("http://8.8.8.8/").unwrap().is_loopback);
    }

    #[test]
    fn ipv4_mapped_ipv6_is_canonicalized() {
        let target = validate("http://[::ffff:10.0.0.1]/").unwrap();
        assert!(target.is_local);
        assert!(!target.is_loopback);
    }

    #[test]
    fn unlimited_requires_acknowledgement() {
        let mut cli = Cli::parse_from(["lat", "http://127.0.0.1/", "--unlimited"]);
        assert!(enforce_caps(&cli).is_err());
        cli.acknowledge_risk = true;
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn assume_authorized_requires_acknowledgement() {
        let mut cli = Cli::parse_from(["lat", "http://127.0.0.1/", "--assume-authorized"]);
        assert!(enforce_caps(&cli).is_err());
        cli.acknowledge_risk = true;
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn proxy_requires_acknowledgement() {
        let mut cli = Cli::parse_from([
            "lat",
            "http://127.0.0.1/",
            "--proxy",
            "http://127.0.0.1:8080",
        ]);
        assert!(enforce_caps(&cli).is_err());
        cli.acknowledge_risk = true;
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn prometheus_requires_a_token() {
        let mut cli =
            Cli::parse_from(["lat", "http://127.0.0.1/", "--prometheus", "127.0.0.1:9100"]);
        assert!(enforce_caps(&cli).is_err());
        cli.prometheus_token = Some("secret".to_owned());
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn public_ip_passes_with_explicit_authorization() {
        let target = validate("http://8.8.8.8/").unwrap();
        assert!(authorize(&target, true).is_ok());
    }

    #[test]
    fn rejects_non_http_schemes() {
        assert!(validate("ftp://127.0.0.1/").is_err());
        assert!(validate("file:///etc/passwd").is_err());
    }

    #[test]
    fn credentials_in_url_are_rejected() {
        let error = validate("http://user:secret@127.0.0.1/").unwrap_err();
        assert!(
            error.to_string().contains("credentials"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn unlimited_and_assume_require_acknowledgement() {
        let mut cli = Cli::parse_from([
            "lat",
            "http://127.0.0.1/",
            "--unlimited",
            "--assume-authorized",
        ]);
        assert!(enforce_caps(&cli).is_err());
        cli.acknowledge_risk = true;
        assert!(enforce_caps(&cli).is_ok());
    }

    #[test]
    fn rejects_unsafe_addresses() {
        assert!(validate("http://0.0.0.0/").is_err());
        assert!(validate("http://255.255.255.255/").is_err());
        assert!(validate("http://[::]/").is_err());
    }
}
