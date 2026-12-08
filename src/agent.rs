//! Distributed runs: a small master/agent protocol that splits concurrency
//! across machines and merges their histograms.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use hdrhistogram::serialization::{Serializer, V2Serializer};
use hdrhistogram::Histogram;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use clap::Parser;

use crate::cli::Cli;
use crate::engine::{self, Config};
use crate::guard;
use crate::metrics::{Summary, WorkerStats};

/// How long the master waits for an agent to accept and answer a job.
use crate::limits::HANDSHAKE_TIMEOUT;
/// Connections the agent serves at the same time.
use crate::limits::MAX_CONNECTIONS;
/// Jobs the agent runs at the same time.
use crate::limits::MAX_JOBS;
/// Upper bound for one protocol line, in bytes.
use crate::limits::MAX_LINE_BYTES;

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    #[serde(default)]
    pub token: Option<String>,
    pub target: String,
    pub concurrency: u64,
    pub duration_secs: u64,
    pub timeout_secs: u64,
    #[serde(default)]
    pub unlimited: bool,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub headers: Vec<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
    #[serde(default)]
    pub insecure: bool,
    #[serde(default)]
    pub ca_cert: Option<String>,
    #[serde(default)]
    pub client_cert: Option<String>,
    #[serde(default)]
    pub client_key: Option<String>,
    #[serde(default)]
    pub http2: bool,
    #[serde(default)]
    pub no_http2: bool,
    #[serde(default)]
    pub transport: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub attempted: u64,
    #[serde(default)]
    pub completed: u64,
    #[serde(default)]
    pub transport_errors: u64,
    #[serde(default)]
    pub http_errors: u64,
    #[serde(default)]
    pub server_errors: u64,
    #[serde(default)]
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub latency: String,
    #[serde(default)]
    pub ttfb: String,
    #[serde(default)]
    pub corrected: String,
    #[serde(default)]
    pub queue: String,
    #[serde(default)]
    pub status: BTreeMap<u16, u64>,
}

impl Report {
    fn from_stats(stats: &WorkerStats) -> Result<Self> {
        Ok(Self {
            error: None,
            attempted: stats.attempted,
            completed: stats.completed,
            transport_errors: stats.transport_errors,
            http_errors: stats.http_errors,
            server_errors: stats.server_errors,
            checks_failed: stats.checks_failed,
            capture_errors: stats.capture_errors,
            bytes: stats.bytes,
            latency: encode_hist(&stats.latency_us)?,
            ttfb: encode_hist(&stats.ttfb_us)?,
            corrected: encode_hist(&stats.corrected_us)?,
            queue: encode_hist(&stats.queue_us)?,
            status: stats.status.clone(),
        })
    }

    fn into_stats(self) -> Result<WorkerStats> {
        if let Some(error) = self.error {
            bail!("agent failed: {error}");
        }
        let mut stats = WorkerStats::new();
        stats.attempted = self.attempted;
        stats.completed = self.completed;
        stats.transport_errors = self.transport_errors;
        stats.http_errors = self.http_errors;
        stats.server_errors = self.server_errors;
        stats.checks_failed = self.checks_failed;
        stats.capture_errors = self.capture_errors;
        stats.bytes = self.bytes;
        stats.latency_us = decode_hist(&self.latency)?;
        stats.ttfb_us = decode_hist(&self.ttfb)?;
        stats.corrected_us = decode_hist(&self.corrected)?;
        stats.queue_us = decode_hist(&self.queue)?;
        stats.status = self.status;
        Ok(stats)
    }
}

fn encode_hist(hist: &Histogram<u64>) -> Result<String> {
    let mut bytes = Vec::new();
    V2Serializer::new()
        .serialize(hist, &mut bytes)
        .context("cannot serialize the latency histogram")?;
    Ok(base64_encode(&bytes))
}

fn decode_hist(encoded: &str) -> Result<Histogram<u64>> {
    // The base64 payload is bounded by MAX_LINE_BYTES above. Decode through the
    // sibling shard path so the declared serialized length and the 1 MiB cap
    // are both enforced before the deserializer allocates.
    let bytes = base64_decode(encoded).context("invalid histogram encoding")?;
    crate::shard::decode(&bytes).context("cannot deserialize the latency histogram")
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(BASE64[(n >> 18) as usize & 63] as char);
        out.push(BASE64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => bail!("invalid base64 byte"),
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    use sha2::{Digest as _, Sha256};
    // Compare fixed-size digests so the comparison time never depends on the
    // length of the secret.
    let a = Sha256::digest(left.as_bytes());
    let b = Sha256::digest(right.as_bytes());
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Split the total concurrency across agents, giving the remainder to the
/// first ones.
pub fn split_concurrency(total: usize, agents: usize) -> Vec<u64> {
    if agents == 0 {
        return Vec::new();
    }
    let base = total / agents;
    let rest = total % agents;
    (0..agents)
        .map(|index| (base + usize::from(index < rest)) as u64)
        .collect()
}

pub async fn serve(listener: TcpListener, token: Option<String>, allow_public: bool) -> Result<()> {
    let token = token.filter(|value| !value.is_empty());
    if token.is_none() {
        bail!("the agent requires a non-empty token; pass --token or set LAT_AGENT_TOKEN");
    }
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let jobs = Arc::new(Semaphore::new(MAX_JOBS));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(_) => continue,
        };
        let permit = match connections.clone().acquire_owned().await {
            Ok(permit) => permit,
            Err(_) => continue,
        };
        let token = token.clone();
        let jobs = jobs.clone();
        tokio::spawn(async move {
            let _ = handle(stream, peer, token, jobs, allow_public).await;
            drop(permit);
        });
    }
}

async fn handle(
    stream: TcpStream,
    peer: SocketAddr,
    token: Option<String>,
    jobs: Arc<Semaphore>,
    allow_public: bool,
) -> Result<()> {
    let (read, mut write) = stream.into_split();
    let reader = BufReader::new(read);
    let mut line = String::new();
    let read = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        reader.take(MAX_LINE_BYTES).read_line(&mut line).await
    })
    .await
    .context("the job request timed out")??;
    if read == 0 {
        return Ok(());
    }
    let report = match serde_json::from_str::<Job>(line.trim()) {
        Ok(job) => {
            let slot = tokio::time::timeout(HANDSHAKE_TIMEOUT, jobs.acquire_owned()).await;
            match slot {
                Ok(Ok(permit)) => {
                    let report = match run_job(job, token, allow_public).await {
                        Ok(report) => report,
                        Err(error) => Report::failed(&format!("{error:#}")),
                    };
                    drop(permit);
                    report
                }
                Ok(Err(_)) => return Ok(()),
                Err(_) => Report::failed("no job slot became free; retry later"),
            }
        }
        Err(error) => Report::failed(&format!("invalid job from {peer}: {error}")),
    };
    let mut body = serde_json::to_vec(&report).context("cannot encode the agent report")?;
    body.push(b'\n');
    write
        .write_all(&body)
        .await
        .context("cannot reply to the master")?;
    write.flush().await?;
    Ok(())
}

impl Report {
    fn failed(message: &str) -> Self {
        Self {
            error: Some(message.to_owned()),
            attempted: 0,
            completed: 0,
            transport_errors: 0,
            http_errors: 0,
            server_errors: 0,
            checks_failed: 0,
            capture_errors: 0,
            bytes: 0,
            latency: String::new(),
            ttfb: String::new(),
            corrected: String::new(),
            queue: String::new(),
            status: BTreeMap::new(),
        }
    }
}

async fn run_job(job: Job, token: Option<String>, allow_public: bool) -> Result<Report> {
    match (&token, &job.token) {
        (Some(expected), Some(given)) if constant_time_eq(expected, given) => {}
        _ => bail!("unauthorized"),
    }
    if job.concurrency == 0 {
        bail!("concurrency must be at least 1");
    }
    if job.duration_secs == 0 {
        bail!("duration must be at least 1 second");
    }
    if job.concurrency > guard::MAX_CONCURRENCY as u64 {
        bail!(
            "concurrency exceeds the agent ceiling of {}",
            guard::MAX_CONCURRENCY
        );
    }
    if job.duration_secs > guard::MAX_DURATION.as_secs() {
        bail!(
            "duration exceeds the agent ceiling of {}s",
            guard::MAX_DURATION.as_secs()
        );
    }
    if job.timeout_secs == 0 || job.timeout_secs > guard::MAX_TIMEOUT.as_secs() {
        bail!(
            "timeout must be between 1 and {} seconds",
            guard::MAX_TIMEOUT.as_secs()
        );
    }
    let mut args = vec![
        "lat".to_owned(),
        job.target.clone(),
        "-c".to_owned(),
        job.concurrency.to_string(),
        "-d".to_owned(),
        format!("{}s", job.duration_secs),
        "--timeout".to_owned(),
        job.timeout_secs.to_string(),
        "--no-tui".to_owned(),
    ];
    if let Some(method) = &job.method {
        args.push("-m".to_owned());
        args.push(method.clone());
    }
    for header in &job.headers {
        args.push("-H".to_owned());
        args.push(header.clone());
    }
    if let Some(body) = &job.body {
        args.push("-b".to_owned());
        args.push(body.clone());
    }
    if let Some(auth) = &job.auth {
        args.push("-H".to_owned());
        args.push(format!("Authorization: {auth}"));
    }
    if job.insecure {
        args.push("--insecure".to_owned());
    }
    if let Some(path) = &job.ca_cert {
        args.push("--ca-cert".to_owned());
        args.push(path.clone());
    }
    if let Some(path) = &job.client_cert {
        args.push("--client-cert".to_owned());
        args.push(path.clone());
    }
    if let Some(path) = &job.client_key {
        args.push("--client-key".to_owned());
        args.push(path.clone());
    }
    if job.http2 {
        args.push("--http2".to_owned());
    }
    if job.no_http2 {
        args.push("--no-http2".to_owned());
    }
    if let Some(transport) = &job.transport {
        args.push("--transport".to_owned());
        args.push(transport.clone());
    }
    if job.unlimited {
        args.push("--unlimited".to_owned());
        args.push("--acknowledge-risk".to_owned());
    }
    let cli = Cli::try_parse_from(&args).map_err(|error| anyhow::anyhow!("{error}"))?;
    guard::enforce_caps(&cli)?;
    let target = cli
        .target
        .as_deref()
        .context("the job has no target")
        .and_then(guard::validate)?;
    if !target.is_loopback && !allow_public {
        bail!(
            "the agent refuses non-loopback target '{}'; start it with --allow-public to opt in",
            target.host
        );
    }
    eprintln!(
        "agent job accepted: {} connections for {}",
        job.concurrency,
        crate::report::redact_url(target.url.as_str())
    );
    let cfg = Arc::new(Config::from_cli(&cli, &target)?);
    let data = engine::run_data(cfg, Instant::now(), None, false).await?;
    Report::from_stats(&data.stats)
}

/// Run one distributed load test across the configured agents.
pub async fn run(
    cfg: Arc<Config>,
    mut agents: Vec<SocketAddr>,
    token: Option<String>,
    progress: Option<tokio::sync::watch::Sender<Summary>>,
) -> Result<Summary> {
    use crate::engine::Mode;
    let concurrency = match cfg.mode {
        Mode::Closed { concurrency } => concurrency,
        Mode::Open { .. } => bail!("distributed runs are closed-loop only; drop -r/--rate"),
    };
    if agents.is_empty() {
        bail!("no agents configured");
    }
    agents.sort_unstable();
    agents.dedup();
    let target = cfg.uri.to_string();
    let method = Some(cfg.method.to_string());
    let headers: Vec<String> = cfg
        .headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "host" | "content-length" | "connection" | "transfer-encoding"
            )
        })
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    let body = if cfg.body.is_empty() {
        None
    } else {
        Some(
            std::str::from_utf8(&cfg.body)
                .context("distributed runs require a UTF-8 request body")?
                .to_owned(),
        )
    };
    let auth = cfg.auth.clone();
    let insecure = cfg.tls.insecure;
    let ca_cert = cfg
        .tls
        .ca_cert
        .as_ref()
        .map(|path| path.display().to_string());
    let client_cert = cfg
        .tls
        .client_cert
        .as_ref()
        .map(|path| path.display().to_string());
    let client_key = cfg
        .tls
        .client_key
        .as_ref()
        .map(|path| path.display().to_string());
    let http2 = cfg.http2_only;
    let splits = split_concurrency(concurrency, agents.len());
    let started = Instant::now();
    let mut tasks = Vec::with_capacity(agents.len());
    for (addr, share) in agents
        .into_iter()
        .zip(splits)
        .filter(|(_, share)| *share > 0)
    {
        let job = Job {
            token: token.clone(),
            target: target.clone(),
            concurrency: share,
            duration_secs: cfg.duration.as_secs().max(1),
            timeout_secs: cfg.timeout.as_secs().max(1),
            unlimited: true,
            method: method.clone(),
            headers: headers.clone(),
            body: body.clone(),
            auth: auth.clone(),
            insecure,
            ca_cert: ca_cert.clone(),
            client_cert: client_cert.clone(),
            client_key: client_key.clone(),
            http2,
            no_http2: false,
            transport: None,
        };
        let wait = Duration::from_secs(job.duration_secs).saturating_add(HANDSHAKE_TIMEOUT);
        tasks.push(tokio::spawn(async move {
            let mut stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(addr))
                .await
                .context("connecting to the agent timed out")?
                .with_context(|| format!("cannot connect to the agent at {addr}"))?;
            let mut body = serde_json::to_vec(&job).context("cannot encode the job")?;
            body.push(b'\n');
            stream
                .write_all(&body)
                .await
                .with_context(|| format!("cannot send the job to {addr}"))?;
            let (read, _write) = stream.into_split();
            let reader = BufReader::new(read);
            let mut line = String::new();
            tokio::time::timeout(wait, reader.take(MAX_LINE_BYTES).read_line(&mut line))
                .await
                .context("the agent report timed out")?
                .with_context(|| format!("cannot read the report from {addr}"))?;
            let report: Report = serde_json::from_str(line.trim())
                .with_context(|| format!("invalid report from {addr}"))?;
            report.into_stats().context("agent report")
        }));
    }

    let mut stats = WorkerStats::new();
    let mut failed = 0usize;
    let mut answered = 0usize;
    for task in tasks {
        match task.await.context("an agent task panicked")? {
            Ok(agent) => {
                stats.merge(agent);
                answered += 1;
            }
            Err(err) => {
                failed += 1;
                eprintln!("lat: agent failed: {err:#}");
            }
        }
    }
    if answered == 0 {
        bail!("every agent failed; no results to report");
    }
    if failed > 0 {
        eprintln!(
            "lat: {failed} of {} agents failed; the summary covers the rest",
            failed + answered
        );
    }
    let elapsed = started.elapsed();
    let summary = crate::metrics::summarize(stats, elapsed, 0);
    if let Some(tx) = &progress {
        let _ = tx.send(summary.clone());
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_histograms() {
        let mut hist = crate::metrics::new_hist();
        for value in [10u64, 20, 30, 40, 50] {
            hist.record(value).unwrap();
        }
        let encoded = encode_hist(&hist).unwrap();
        let decoded = decode_hist(&encoded).unwrap();
        assert_eq!(decoded.len(), 5);
        assert_eq!(decoded.max(), 50);
    }

    #[test]
    fn rejects_a_histogram_that_declares_more_than_it_carries() {
        // Eight-byte prefix declaring a 4 GiB payload; the decoder must reject
        // it before the deserializer allocates.
        let bytes = [0u8, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF];
        let encoded = base64_encode(&bytes);
        assert!(decode_hist(&encoded).is_err());
    }

    #[test]
    fn splits_concurrency_across_agents() {
        assert_eq!(split_concurrency(10, 3), vec![4, 3, 3]);
        assert_eq!(split_concurrency(2, 4), vec![1, 1, 0, 0]);
        assert!(split_concurrency(10, 0).is_empty());
    }

    #[test]
    fn compares_tokens_without_leaking_length() {
        assert!(constant_time_eq("secret", "secret"));
        assert!(!constant_time_eq("secret", "secre"));
        assert!(!constant_time_eq("secret", "Secret"));
    }
}
