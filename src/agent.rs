//! Distributed runs: a small master/agent protocol that splits concurrency
//! across machines and merges their histograms.
//!
//! The protocol is newline-delimited JSON over TLS. The agent's self-signed
//! certificate is pinned by fingerprint on the master, the token travels only
//! inside the TLS stream before the job, and every job carries a timestamp,
//! a random nonce and an HMAC so a captured job cannot be replayed.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use hdrhistogram::serialization::{Serializer, V2Serializer};
use hdrhistogram::Histogram;
use rand::RngCore as _;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
    ServerName, UnixTime,
};
use rustls::{ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_rustls::client::TlsStream as ClientStream;
use tokio_rustls::server::TlsStream as ServerStream;
use tokio_rustls::{TlsAcceptor, TlsConnector};

use clap::Parser;

use crate::cli::Cli;
use crate::engine::{self, Config};
use crate::guard;
use crate::limits::{
    AGENT_AUTH_TIMEOUT, AGENT_REPLAY_WINDOW, HANDSHAKE_TIMEOUT, MAX_AGENT_AUTH_BYTES,
    MAX_AGENT_JOB_BYTES, MAX_AGENT_REPORT_BYTES, MAX_CONNECTIONS, MAX_JOBS,
};
use crate::metrics::{Sample, StepSummary, Summary, WorkerStats};

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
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
    /// Unix second when the job was issued.
    #[serde(default)]
    pub timestamp: u64,
    /// Random 128-bit nonce, hex encoded.
    #[serde(default)]
    pub nonce: String,
    /// HMAC-SHA256 over the canonical job fields, hex encoded.
    #[serde(default)]
    pub signature: String,
}

impl Job {
    fn canonical(&self) -> String {
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.target,
            self.concurrency,
            self.duration_secs,
            self.timeout_secs,
            self.method.as_deref().unwrap_or(""),
            self.timestamp,
            self.nonce
        )
    }

    fn sign(&mut self, token: &str) {
        self.signature = hex(&hmac_sha256(token.as_bytes(), self.canonical().as_bytes()));
    }

    fn verify_signature(&self, token: &str) -> bool {
        let expected = hex(&hmac_sha256(token.as_bytes(), self.canonical().as_bytes()));
        constant_time_eq(&expected, &self.signature)
    }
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
    pub ok: u64,
    #[serde(default)]
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub dropped: u64,
    #[serde(default)]
    pub elapsed_s: f64,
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
    #[serde(default)]
    pub timeline: Vec<Sample>,
    #[serde(default)]
    pub steps: Vec<StepSummary>,
}

type AgentParts = (WorkerStats, u64, f64, Vec<Sample>, Vec<StepSummary>);

impl Report {
    fn from_run(data: &engine::RunData) -> Result<Self> {
        let stats = &data.stats;
        Ok(Self {
            error: None,
            attempted: stats.attempted,
            completed: stats.completed,
            transport_errors: stats.transport_errors,
            http_errors: stats.http_errors,
            server_errors: stats.server_errors,
            ok: stats.ok,
            checks_failed: stats.checks_failed,
            capture_errors: stats.capture_errors,
            bytes: stats.bytes,
            dropped: data.summary.dropped,
            elapsed_s: data.summary.elapsed_s,
            latency: encode_hist(&stats.latency_us)?,
            ttfb: encode_hist(&stats.ttfb_us)?,
            corrected: encode_hist(&stats.corrected_us)?,
            queue: encode_hist(&stats.queue_us)?,
            status: stats.status.clone(),
            timeline: data.summary.timeline.clone(),
            steps: data.summary.steps.clone(),
        })
    }

    fn failed(message: &str) -> Self {
        Self {
            error: Some(message.to_owned()),
            attempted: 0,
            completed: 0,
            transport_errors: 0,
            http_errors: 0,
            server_errors: 0,
            ok: 0,
            checks_failed: 0,
            capture_errors: 0,
            bytes: 0,
            dropped: 0,
            elapsed_s: 0.0,
            latency: String::new(),
            ttfb: String::new(),
            corrected: String::new(),
            queue: String::new(),
            status: BTreeMap::new(),
            timeline: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn into_parts(self) -> Result<AgentParts> {
        if let Some(error) = self.error {
            bail!("agent failed: {error}");
        }
        let mut stats = WorkerStats::new();
        stats.attempted = self.attempted;
        stats.completed = self.completed;
        stats.transport_errors = self.transport_errors;
        stats.http_errors = self.http_errors;
        stats.server_errors = self.server_errors;
        stats.ok = self.ok;
        stats.checks_failed = self.checks_failed;
        stats.capture_errors = self.capture_errors;
        stats.bytes = self.bytes;
        stats.latency_us = decode_hist(&self.latency)?;
        stats.ttfb_us = decode_hist(&self.ttfb)?;
        stats.corrected_us = decode_hist(&self.corrected)?;
        stats.queue_us = decode_hist(&self.queue)?;
        stats.status = self.status;
        Ok((
            stats,
            self.dropped,
            self.elapsed_s,
            self.timeline,
            self.steps,
        ))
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
    // The base64 payload is bounded by MAX_AGENT_REPORT_BYTES above. Decode
    // through the sibling shard path so the declared serialized length and the
    // 1 MiB histogram cap are both enforced before the deserializer allocates.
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

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut padded = [0u8; BLOCK];
    if key.len() > BLOCK {
        padded[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        padded[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(padded.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(padded.map(|byte| byte ^ 0x5c));
    outer.update(inner);
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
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

// ---------------------------------------------------------------------------
// TLS identity and certificate pinning
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct Identity {
    config: Arc<ServerConfig>,
    pub fingerprint: String,
}

pub async fn identity(cert: Option<PathBuf>, key: Option<PathBuf>) -> Result<Identity> {
    let (certs, key) = match (cert, key) {
        (Some(cert), Some(key)) => load_identity_files(&cert, &key)?,
        (None, None) => load_or_generate_default()?,
        _ => bail!("--tls-cert and --tls-key must be given together"),
    };
    let fingerprint = hex(&Sha256::digest(certs[0].as_ref()));
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("invalid agent TLS certificate or key")?;
    Ok(Identity {
        config: Arc::new(config),
        fingerprint,
    })
}

fn load_identity_files(
    cert: &Path,
    key: &Path,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let cert_bytes =
        std::fs::read(cert).with_context(|| format!("cannot read {}", cert.display()))?;
    let key_bytes = std::fs::read(key).with_context(|| format!("cannot read {}", key.display()))?;
    parse_identity(&cert_bytes, &key_bytes)
}

fn load_or_generate_default() -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let path = crate::paths::data_dir().join("agent-tls.pem");
    if path.exists() {
        let bytes = std::fs::read(&path)
            .with_context(|| format!("cannot read the agent identity at {}", path.display()))?;
        if let Ok(identity) = parse_identity(&bytes, &bytes) {
            return Ok(identity);
        }
        eprintln!(
            "lat: {} is not a usable agent identity; generating a new one",
            path.display()
        );
    }
    let generated = rcgen::generate_simple_self_signed(vec!["lat-agent".to_owned()])
        .context("cannot generate the agent TLS certificate")?;
    let cert = generated.cert.der().to_vec();
    let key = generated.key_pair.serialize_der();
    let pem = format!(
        "{}{}",
        pem_block("CERTIFICATE", &cert),
        pem_block("PRIVATE KEY", &key)
    );
    if let Err(error) = crate::paths::write_private(&path, pem.as_bytes()) {
        eprintln!(
            "lat: cannot persist the agent identity to {} ({error:#}); using it in memory",
            path.display()
        );
    }
    parse_identity(pem.as_bytes(), pem.as_bytes())
}

fn parse_identity(
    cert_bytes: &[u8],
    key_bytes: &[u8],
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let certs: Vec<CertificateDer<'static>> = pem_blocks(cert_bytes, &["CERTIFICATE"])?
        .into_iter()
        .map(|(_, der)| CertificateDer::from(der))
        .collect();
    if certs.is_empty() {
        bail!("the agent certificate PEM contains no certificate");
    }
    let keys = pem_blocks(
        key_bytes,
        &["PRIVATE KEY", "RSA PRIVATE KEY", "EC PRIVATE KEY"],
    )?;
    let (label, der) = keys
        .into_iter()
        .next()
        .context("the agent key PEM contains no private key")?;
    let key = match label.as_str() {
        "PRIVATE KEY" => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der)),
        "RSA PRIVATE KEY" => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der)),
        "EC PRIVATE KEY" => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der)),
        _ => bail!("unsupported PEM key label {label}"),
    };
    Ok((certs, key))
}

/// Minimal PEM reader: returns the decoded DER blocks whose label is in
/// `wanted`. Keeping this local avoids an unmaintained PEM crate.
fn pem_blocks(bytes: &[u8], wanted: &[&str]) -> Result<Vec<(String, Vec<u8>)>> {
    let text = std::str::from_utf8(bytes).context("the PEM file is not UTF-8")?;
    let mut out = Vec::new();
    let mut label: Option<String> = None;
    let mut body = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("-----BEGIN ") {
            if label.is_some() {
                bail!("the PEM file has a nested BEGIN block");
            }
            label = Some(rest.trim_end_matches('-').trim().to_owned());
            body.clear();
        } else if let Some(rest) = line.strip_prefix("-----END ") {
            let end = rest.trim_end_matches('-').trim();
            let current = label
                .take()
                .context("the PEM file has an END without BEGIN")?;
            if current != end {
                bail!("the PEM file closes {current} with END {end}");
            }
            if wanted.contains(&current.as_str()) {
                out.push((current, base64_decode(&body).context("invalid PEM base64")?));
            }
            body.clear();
        } else if label.is_some() {
            body.push_str(line);
        }
    }
    if label.is_some() {
        bail!("the PEM file has an unterminated block");
    }
    Ok(out)
}

fn pem_block(label: &str, der: &[u8]) -> String {
    use base64::Engine as _;
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

#[derive(Debug)]
struct PinnedCertificate {
    expected: [u8; 32],
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let digest = Sha256::digest(end_entity.as_ref());
        if digest.as_slice() == self.expected {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "agent certificate fingerprint mismatch".to_owned(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn parse_fingerprint(raw: &str) -> Result<[u8; 32]> {
    let raw = raw.trim();
    if raw.len() != 64 {
        bail!("an agent fingerprint must be 64 hex characters");
    }
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&raw[index * 2..index * 2 + 2], 16)
            .context("an agent fingerprint must be hex")?;
    }
    Ok(out)
}

#[allow(deprecated)]
async fn connect(addr: SocketAddr, fingerprint: [u8; 32]) -> Result<ClientStream<TcpStream>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinnedCertificate {
        expected: fingerprint,
        provider,
    });
    let config = ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));
    let stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(addr))
        .await
        .context("connecting to the agent timed out")?
        .with_context(|| format!("cannot connect to the agent at {addr}"))?;
    let name =
        ServerName::try_from("lat-agent".to_owned()).context("the agent TLS name is invalid")?;
    tokio::time::timeout(HANDSHAKE_TIMEOUT, connector.connect(name, stream))
        .await
        .context("the agent TLS handshake timed out")?
        .context("the agent TLS handshake failed")
}

// ---------------------------------------------------------------------------
// Agent server
// ---------------------------------------------------------------------------

pub async fn serve(
    listener: TcpListener,
    identity: Identity,
    token: Option<String>,
    allow_public: bool,
) -> Result<()> {
    let token = token.filter(|value| !value.is_empty());
    if token.is_none() {
        bail!("the agent requires a non-empty token; pass --token or set LAT_AGENT_TOKEN");
    }
    let acceptor = TlsAcceptor::from(identity.config);
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let jobs = Arc::new(Semaphore::new(MAX_JOBS));
    let replay = Arc::new(Mutex::new(HashMap::new()));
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
        let acceptor = acceptor.clone();
        let replay = replay.clone();
        tokio::spawn(async move {
            let tls = match tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
                Ok(Ok(tls)) => tls,
                _ => {
                    drop(permit);
                    return;
                }
            };
            let _ = handle(tls, peer, token, jobs, replay, allow_public).await;
            drop(permit);
        });
    }
}

async fn handle(
    stream: ServerStream<TcpStream>,
    peer: SocketAddr,
    token: Option<String>,
    jobs: Arc<Semaphore>,
    replay: Arc<Mutex<HashMap<String, u64>>>,
    allow_public: bool,
) -> Result<()> {
    let expected = token.context("the agent has no token")?;
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = tokio::io::BufReader::new(read);

    // Authenticate before reading a job line, and cap the pre-auth read at a
    // few KiB so an unauthenticated peer cannot make the agent buffer 1 MiB.
    let mut auth = String::new();
    let read = tokio::time::timeout(
        AGENT_AUTH_TIMEOUT,
        read_line_bounded(&mut reader, MAX_AGENT_AUTH_BYTES, &mut auth),
    )
    .await
    .context("the agent authentication timed out")??;
    if read == 0 {
        return Ok(());
    }
    let given = auth
        .trim_end_matches(['\r', '\n'])
        .strip_prefix("AUTH ")
        .unwrap_or("");
    if !constant_time_eq(&expected, given) {
        send_failed(&mut write, "unauthorized").await?;
        return Ok(());
    }

    let slot = match tokio::time::timeout(HANDSHAKE_TIMEOUT, jobs.acquire_owned()).await {
        Ok(Ok(permit)) => permit,
        Ok(Err(_)) => return Ok(()),
        Err(_) => {
            send_failed(&mut write, "no job slot became free; retry later").await?;
            return Ok(());
        }
    };

    let mut line = String::new();
    let read = tokio::time::timeout(
        HANDSHAKE_TIMEOUT,
        read_line_bounded(&mut reader, MAX_AGENT_JOB_BYTES, &mut line),
    )
    .await
    .context("the job request timed out")??;
    if read == 0 {
        return Ok(());
    }
    let report = match serde_json::from_str::<Job>(line.trim()) {
        Ok(job) => match authorize_job(&job, &expected, &replay) {
            Ok(()) => match run_job(job, allow_public).await {
                Ok(report) => report,
                Err(error) => Report::failed(&format!("{error:#}")),
            },
            Err(error) => Report::failed(&format!("{error:#}")),
        },
        Err(error) => Report::failed(&format!("invalid job from {peer}: {error}")),
    };
    drop(slot);

    let mut body = serde_json::to_vec(&report).context("cannot encode the agent report")?;
    body.push(b'\n');
    if body.len() as u64 > MAX_AGENT_REPORT_BYTES {
        body = serde_json::to_vec(&Report::failed(
            "the agent report is larger than the 16 MiB protocol limit",
        ))
        .context("cannot encode the agent report")?;
        body.push(b'\n');
    }
    write
        .write_all(&body)
        .await
        .context("cannot reply to the master")?;
    write.flush().await?;
    Ok(())
}

fn authorize_job(job: &Job, token: &str, replay: &Arc<Mutex<HashMap<String, u64>>>) -> Result<()> {
    if !job.verify_signature(token) {
        bail!("unauthorized");
    }
    if job.nonce.len() < 16 || job.nonce.len() > 128 {
        bail!("invalid job nonce");
    }
    let now = unix_now();
    if job.timestamp.abs_diff(now) > AGENT_REPLAY_WINDOW {
        bail!(
            "the job timestamp is outside the ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬ÃƒÂ¢Ã¢â‚¬Å¾Ã‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã‚Â¦ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã¢â‚¬Â ÃƒÂ¢Ã¢â€šÂ¬Ã¢â€žÂ¢ÃƒÆ’Ã†â€™Ãƒâ€šÃ‚Â¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡Ãƒâ€šÃ‚Â¬ÃƒÆ’Ã¢â‚¬Â¦Ãƒâ€šÃ‚Â¡ÃƒÆ’Ã†â€™Ãƒâ€ Ã¢â‚¬â„¢ÃƒÆ’Ã‚Â¢ÃƒÂ¢Ã¢â‚¬Å¡Ã‚Â¬Ãƒâ€¦Ã‚Â¡ÃƒÆ’Ã†â€™ÃƒÂ¢Ã¢â€šÂ¬Ã…Â¡ÃƒÆ’Ã¢â‚¬Å¡Ãƒâ€šÃ‚Â±{}s window",
            AGENT_REPLAY_WINDOW
        );
    }
    let mut cache = replay.lock().expect("the replay cache is not poisoned");
    cache.retain(|_, seen| now.saturating_sub(*seen) <= AGENT_REPLAY_WINDOW);
    if cache.contains_key(&job.nonce) {
        bail!("replayed job nonce");
    }
    cache.insert(job.nonce.clone(), now);
    Ok(())
}

async fn send_failed<W: AsyncWrite + Unpin>(writer: &mut W, message: &str) -> Result<()> {
    let mut body = serde_json::to_vec(&Report::failed(message))?;
    body.push(b'\n');
    writer.write_all(&body).await?;
    writer.flush().await?;
    Ok(())
}

async fn read_line_bounded<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: u64,
    line: &mut String,
) -> Result<usize> {
    let mut out = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        let take = available
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|index| index + 1)
            .unwrap_or(available.len());
        if out.len() as u64 + take as u64 > max {
            bail!("a protocol line exceeds the {max} byte limit");
        }
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        if out.last() == Some(&b'\n') {
            break;
        }
    }
    let read = out.len();
    *line = String::from_utf8(out).context("a protocol line is not UTF-8")?;
    Ok(read)
}

async fn run_job(job: Job, allow_public: bool) -> Result<Report> {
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
            target.url.host_str().unwrap_or("<unknown>")
        );
    }
    eprintln!(
        "lat: agent job accepted: {} connections for {}",
        job.concurrency,
        crate::report::redact_url(target.url.as_str())
    );
    let cfg = Arc::new(Config::from_cli(&cli, &target)?);
    let data = engine::run_data(cfg, Instant::now(), None, false).await?;
    Report::from_run(&data)
}

// ---------------------------------------------------------------------------
// Master
// ---------------------------------------------------------------------------

/// Run one distributed load test across the configured agents.
pub async fn run(
    cfg: Arc<Config>,
    agents: Vec<Vec<SocketAddr>>,
    tokens: Vec<String>,
    fingerprints: Vec<String>,
    progress: Option<tokio::sync::watch::Sender<Summary>>,
) -> Result<engine::RunData> {
    use crate::engine::Mode;
    let concurrency = match cfg.mode {
        Mode::Closed { concurrency } => concurrency,
        Mode::Open { .. } => bail!("distributed runs are closed-loop only; drop -r/--rate"),
    };
    if agents.is_empty() {
        bail!("no agents configured");
    }
    if tokens.is_empty() {
        bail!("--agents requires --agent-token or LAT_AGENT_TOKEN");
    }
    if fingerprints.is_empty() {
        bail!("--agents requires --agent-fingerprint");
    }
    if tokens.len() != 1 && tokens.len() != agents.len() {
        bail!(
            "give one --agent-token value or exactly one per agent ({} agents, {} tokens)",
            agents.len(),
            tokens.len()
        );
    }
    if fingerprints.len() != 1 && fingerprints.len() != agents.len() {
        bail!(
            "give one --agent-fingerprint value or exactly one per agent ({} agents, {} fingerprints)",
            agents.len(),
            fingerprints.len()
        );
    }
    let token_for = |index: usize| -> &str {
        tokens
            .get(index)
            .or_else(|| tokens.first())
            .map(String::as_str)
            .unwrap_or_default()
    };
    let fingerprint_for = |index: usize| -> &str {
        fingerprints
            .get(index)
            .or_else(|| fingerprints.first())
            .map(String::as_str)
            .unwrap_or_default()
    };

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
    for (index, (addresses, share)) in agents
        .into_iter()
        .zip(splits)
        .filter(|(_, share)| *share > 0)
        .enumerate()
    {
        let token = token_for(index).to_owned();
        let fingerprint = fingerprint_for(index).to_owned();
        let mut job = Job {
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
            timestamp: unix_now(),
            nonce: {
                let mut bytes = [0u8; 16];
                rand::rng().fill_bytes(&mut bytes);
                hex(&bytes)
            },
            signature: String::new(),
        };
        job.sign(&token);
        let wait = Duration::from_secs(job.duration_secs).saturating_add(HANDSHAKE_TIMEOUT);
        tasks.push(tokio::spawn(async move {
            let expected = parse_fingerprint(&fingerprint)?;
            let mut last_error = None;
            let mut stream = None;
            for addr in addresses {
                match connect(addr, expected).await {
                    Ok(connected) => {
                        stream = Some(connected);
                        break;
                    }
                    Err(error) => last_error = Some(error),
                }
            }
            let mut stream = match stream {
                Some(stream) => stream,
                None => bail!(
                    "no agent address was reachable{}",
                    last_error
                        .as_ref()
                        .map(|error| format!(" (last error: {error:#})"))
                        .unwrap_or_default()
                ),
            };
            let auth_line = format!("AUTH {token}\n");
            let mut body = serde_json::to_vec(&job).context("cannot encode the job")?;
            body.push(b'\n');
            tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
                stream.write_all(auth_line.as_bytes()).await?;
                stream.write_all(&body).await?;
                stream.flush().await?;
                Ok::<(), std::io::Error>(())
            })
            .await
            .context("sending the job to the agent timed out")?
            .with_context(|| {
                format!(
                    "cannot send the job to the agent{}",
                    last_error
                        .map(|error| format!(" (last connect error: {error:#})"))
                        .unwrap_or_default()
                )
            })?;
            let (read, _write) = tokio::io::split(stream);
            let mut reader = tokio::io::BufReader::new(read);
            let mut line = String::new();
            tokio::time::timeout(
                wait,
                read_line_bounded(&mut reader, MAX_AGENT_REPORT_BYTES, &mut line),
            )
            .await
            .context("the agent report timed out")??;
            let report: Report =
                serde_json::from_str(line.trim()).context("the agent report is not valid JSON")?;
            Ok::<Report, anyhow::Error>(report)
        }));
    }

    let mut stats = WorkerStats::new();
    let mut failed = 0usize;
    let mut answered = 0usize;
    let mut dropped = 0u64;
    let mut elapsed_s = 0.0f64;
    let mut timeline: Vec<Sample> = Vec::new();
    let mut steps: Vec<StepSummary> = Vec::new();
    for task in tasks {
        match task.await.context("an agent task panicked")? {
            Ok(report) => match report.into_parts() {
                Ok((agent, agent_dropped, agent_elapsed, agent_timeline, agent_steps)) => {
                    stats.merge(agent);
                    dropped = dropped.saturating_add(agent_dropped);
                    elapsed_s = elapsed_s.max(agent_elapsed);
                    merge_samples(&mut timeline, &agent_timeline);
                    merge_steps(&mut steps, &agent_steps);
                    answered += 1;
                }
                Err(error) => {
                    failed += 1;
                    eprintln!("lat: agent failed: {error:#}");
                }
            },
            Err(error) => {
                failed += 1;
                eprintln!("lat: agent failed: {error:#}");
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
    let elapsed = if elapsed_s > 0.0 {
        started.elapsed().min(Duration::from_secs_f64(elapsed_s))
    } else {
        started.elapsed()
    };
    let mut summary = crate::metrics::summarize(stats, elapsed, dropped);
    summary.timeline = timeline;
    summary.steps = steps;
    summary.agents_failed = failed as u64;
    if let Some(tx) = &progress {
        let _ = tx.send(summary.clone());
    }
    Ok(engine::RunData {
        summary,
        stats: WorkerStats::new(),
        steps: Vec::new(),
        timeline: Vec::new(),
    })
}

fn merge_samples(into: &mut Vec<Sample>, extra: &[Sample]) {
    for sample in extra {
        if let Some(slot) = into
            .iter_mut()
            .find(|slot| (slot.second - sample.second).abs() < 1e-9)
        {
            let previous = slot.completed as f64;
            let added = sample.completed as f64;
            let total = previous + added;
            if total > 0.0 {
                slot.p50_ms = (slot.p50_ms * previous + sample.p50_ms * added) / total;
                slot.p99_ms = (slot.p99_ms * previous + sample.p99_ms * added) / total;
                slot.corrected_p50_ms =
                    (slot.corrected_p50_ms * previous + sample.corrected_p50_ms * added) / total;
                slot.corrected_p99_ms =
                    (slot.corrected_p99_ms * previous + sample.corrected_p99_ms * added) / total;
            }
            slot.completed = slot.completed.saturating_add(sample.completed);
            slot.rps += sample.rps;
            slot.errors = slot.errors.saturating_add(sample.errors);
        } else {
            into.push(sample.clone());
        }
    }
    into.sort_by(|left, right| left.second.total_cmp(&right.second));
}

fn merge_steps(into: &mut Vec<StepSummary>, extra: &[StepSummary]) {
    for step in extra {
        if let Some(slot) = into.iter_mut().find(|slot| slot.name == step.name) {
            let previous = slot.completed as f64;
            let added = step.completed as f64;
            let total = previous + added;
            if total > 0.0 {
                slot.latency_ms.p50 =
                    (slot.latency_ms.p50 * previous + step.latency_ms.p50 * added) / total;
                slot.latency_ms.p99 =
                    (slot.latency_ms.p99 * previous + step.latency_ms.p99 * added) / total;
                slot.ttfb_ms.p50 = (slot.ttfb_ms.p50 * previous + step.ttfb_ms.p50 * added) / total;
                slot.ttfb_ms.p99 = (slot.ttfb_ms.p99 * previous + step.ttfb_ms.p99 * added) / total;
            }
            slot.attempted = slot.attempted.saturating_add(step.attempted);
            slot.completed = slot.completed.saturating_add(step.completed);
            slot.errors = slot.errors.saturating_add(step.errors);
            slot.http_errors = slot.http_errors.saturating_add(step.http_errors);
            slot.ok = slot.ok.saturating_add(step.ok);
            slot.checks_failed = slot.checks_failed.saturating_add(step.checks_failed);
            slot.capture_errors = slot.capture_errors.saturating_add(step.capture_errors);
            slot.bytes = slot.bytes.saturating_add(step.bytes);
            slot.rps += step.rps;
        } else {
            into.push(step.clone());
        }
    }
    into.sort_by(|left, right| left.name.cmp(&right.name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pem_blocks_without_an_external_crate() {
        let cert = pem_block("CERTIFICATE", &[0x30, 0x03, 1, 2, 3]);
        let key = pem_block("PRIVATE KEY", &[0x30, 0x02, 4, 5]);
        let (certs, key) = parse_identity(cert.as_bytes(), key.as_bytes()).unwrap();
        assert_eq!(certs[0].as_ref(), &[0x30, 0x03, 1, 2, 3]);
        assert!(matches!(key, PrivateKeyDer::Pkcs8(_)));
    }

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
    fn signs_and_verifies_a_job() {
        let mut job = Job {
            target: "http://127.0.0.1/".to_owned(),
            concurrency: 2,
            duration_secs: 1,
            timeout_secs: 1,
            unlimited: true,
            method: Some("GET".to_owned()),
            headers: Vec::new(),
            body: None,
            auth: None,
            insecure: false,
            ca_cert: None,
            client_cert: None,
            client_key: None,
            http2: false,
            no_http2: false,
            transport: None,
            timestamp: unix_now(),
            nonce: "0123456789abcdef0123456789abcdef".to_owned(),
            signature: String::new(),
        };
        job.sign("secret");
        assert!(job.verify_signature("secret"));
        assert!(!job.verify_signature("other"));
        job.target = "http://127.0.0.1:2/".to_owned();
        assert!(!job.verify_signature("secret"));
    }

    #[test]
    fn replay_cache_rejects_the_same_nonce() {
        let token = "secret";
        let mut job = Job {
            target: "http://127.0.0.1/".to_owned(),
            concurrency: 1,
            duration_secs: 1,
            timeout_secs: 1,
            unlimited: false,
            method: None,
            headers: Vec::new(),
            body: None,
            auth: None,
            insecure: false,
            ca_cert: None,
            client_cert: None,
            client_key: None,
            http2: false,
            no_http2: false,
            transport: None,
            timestamp: unix_now(),
            nonce: "abcdef0123456789abcdef0123456789".to_owned(),
            signature: String::new(),
        };
        job.sign(token);
        let cache = Arc::new(Mutex::new(HashMap::new()));
        authorize_job(&job, token, &cache).unwrap();
        assert!(authorize_job(&job, token, &cache).is_err());
    }

    #[test]
    fn rejects_a_stale_timestamp() {
        let token = "secret";
        let mut job = Job {
            target: "http://127.0.0.1/".to_owned(),
            concurrency: 1,
            duration_secs: 1,
            timeout_secs: 1,
            unlimited: false,
            method: None,
            headers: Vec::new(),
            body: None,
            auth: None,
            insecure: false,
            ca_cert: None,
            client_cert: None,
            client_key: None,
            http2: false,
            no_http2: false,
            transport: None,
            timestamp: unix_now().saturating_sub(AGENT_REPLAY_WINDOW + 1),
            nonce: "9876543210abcdef9876543210abcdef".to_owned(),
            signature: String::new(),
        };
        job.sign(token);
        let cache = Arc::new(Mutex::new(HashMap::new()));
        assert!(authorize_job(&job, token, &cache).is_err());
    }
}
