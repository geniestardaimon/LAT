use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::task::{Context as TaskContext, Poll};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};

/// Suppresses worker diagnostics while the TUI owns the terminal; ratatui
/// restores the screen, but a stray line still corrupts the frame and scrollback.
static QUIET: AtomicBool = AtomicBool::new(false);

pub fn set_quiet(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub(crate) fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}
use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{HeaderValue, AUTHORIZATION, COOKIE, SET_COOKIE};
use hyper::{HeaderMap, Method, Request, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::dns::{GaiResolver, Name};
use hyper_util::client::legacy::connect::proxy::Tunnel;
use hyper_util::client::legacy::connect::{Connection, HttpConnector};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use rustls_pki_types::pem::PemObject;
use tokio::sync::{oneshot, watch};
use tokio::time::MissedTickBehavior;
use tower_service::Service;
use url::Url;

use crate::cli::Cli;
use crate::guard::Target;
use crate::metrics::{
    summarize, Percentiles, Sample, StepStats, StepSummary, Summary, WindowStats, WorkerStats,
};
use crate::scenario::{self, Plan, RequestTemplate};
use crate::shard::{encode as hist_encode, SampleBlob};

use serde::Serialize;

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StreamEvent<'a> {
    Sample(&'a Sample),
    Summary(&'a Summary),
}

#[derive(Default)]
pub struct LiveSink {
    ndjson: Mutex<Option<std::io::BufWriter<std::fs::File>>>,
    latest: Mutex<Option<Summary>>,
}

impl LiveSink {
    pub fn attach(&self, file: std::fs::File) {
        if let Ok(mut guard) = self.ndjson.lock() {
            *guard = Some(std::io::BufWriter::new(file));
        }
    }

    pub fn publish(&self, summary: &Summary, sample: &Sample) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = Some(summary.clone());
        }
        self.append(&StreamEvent::Sample(sample));
    }

    pub fn finish(&self, summary: &Summary) {
        if let Ok(mut latest) = self.latest.lock() {
            *latest = Some(summary.clone());
        }
        self.append(&StreamEvent::Summary(summary));
    }

    pub fn latest(&self) -> Option<Summary> {
        self.latest.lock().ok().and_then(|guard| guard.clone())
    }

    fn append(&self, event: &StreamEvent<'_>) {
        let Ok(mut guard) = self.ndjson.lock() else {
            return;
        };
        let Some(writer) = guard.as_mut() else {
            return;
        };
        use std::io::Write;
        if serde_json::to_writer(&mut *writer, event).is_ok() {
            let _ = writer.write_all(b"\n");
            let _ = writer.flush();
        }
    }
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone)]
struct StoredCookie {
    /// Ready-made `name=value` pair so the hot path clones an Arc instead of
    /// formatting a new string while a lock is held.
    pair: Arc<str>,
    domain: String,
    path: String,
    secure: bool,
}

#[derive(Debug, Default)]
pub struct CookieJar {
    values: RwLock<BTreeMap<String, StoredCookie>>,
}

impl CookieJar {
    fn request_header(&self, uri: &hyper::Uri) -> Option<String> {
        let host = uri.host().unwrap_or_default().to_ascii_lowercase();
        let secure = matches!(uri.scheme_str(), Some("https"));
        let request_path = uri.path();
        let values = self
            .values
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut pairs: Vec<Arc<str>> = Vec::new();
        for cookie in values.values() {
            if cookie.secure && !secure {
                continue;
            }
            if !host_matches_domain(&host, &cookie.domain) {
                continue;
            }
            if !path_matches(&cookie.path, request_path) {
                continue;
            }
            pairs.push(cookie.pair.clone());
        }
        drop(values);
        let pairs: Vec<&str> = pairs.iter().map(|pair| &**pair).collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    fn store(&self, headers: &HeaderMap, uri: &hyper::Uri) {
        let host = uri.host().unwrap_or_default().to_ascii_lowercase();
        let request_path = uri.path().to_owned();
        let mut values = self
            .values
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for value in headers.get_all(SET_COOKIE) {
            let Ok(raw) = value.to_str() else {
                continue;
            };
            let mut pieces = raw.split(';');
            let pair = pieces.next().unwrap_or_default().trim();
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if !valid_cookie_name(name) || !valid_cookie_value(value) {
                continue;
            }
            let mut domain = host.clone();
            let mut path = default_cookie_path(&request_path);
            let mut secure = false;
            let mut expired = false;
            let mut reject = false;
            for attribute in pieces {
                let (key, raw_value) = attribute.split_once('=').unwrap_or((attribute, ""));
                match key.trim().to_ascii_lowercase().as_str() {
                    "domain" => {
                        let candidate = raw_value
                            .trim()
                            .trim_start_matches('.')
                            .to_ascii_lowercase();
                        if candidate.is_empty() || !host_matches_domain(&host, &candidate) {
                            reject = true;
                        } else {
                            domain = candidate;
                        }
                    }
                    "path" => {
                        let candidate = raw_value.trim();
                        if candidate.starts_with('/') && valid_cookie_value(candidate) {
                            path = candidate.to_owned();
                        }
                    }
                    "secure" => secure = true,
                    "max-age" => {
                        if let Ok(seconds) = raw_value.trim().parse::<i64>() {
                            expired = seconds <= 0;
                        }
                    }
                    _ => {}
                }
            }
            if reject {
                continue;
            }
            let key = cookie_key(&domain, &path, name);
            if expired || value.is_empty() {
                values.remove(&key);
                continue;
            }
            values.insert(
                key,
                StoredCookie {
                    pair: format!("{name}={value}").into(),
                    domain,
                    path,
                    secure,
                },
            );
        }
    }
}

/// Build the request context a cookie jar needs from the configured origin
/// plus the rendered request path, so `Domain`, `Path` and `Secure` can be
/// evaluated against the real request.
fn cookie_context(base: &hyper::Uri, rendered: &str) -> hyper::Uri {
    let path = match rendered.split_once('?') {
        Some((path, _)) => path,
        None => rendered,
    };
    let path = if path.starts_with("http://") || path.starts_with("https://") {
        url::Url::parse(path)
            .map(|parsed| parsed.path().to_owned())
            .unwrap_or_else(|_| "/".to_owned())
    } else {
        path.to_owned()
    };
    let path = if path.starts_with('/') {
        path
    } else {
        format!("/{path}")
    };
    let scheme = base.scheme_str().unwrap_or("http");
    let authority = base
        .authority()
        .map(|authority| authority.to_string())
        .unwrap_or_default();
    format!("{scheme}://{authority}{path}")
        .parse()
        .unwrap_or_else(|_| base.clone())
}

fn cookie_key(domain: &str, path: &str, name: &str) -> String {
    format!("{domain}\u{0}{path}\u{0}{name}")
}

fn host_matches_domain(host: &str, domain: &str) -> bool {
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

fn path_matches(cookie_path: &str, request_path: &str) -> bool {
    if cookie_path == "/" || cookie_path == request_path {
        return true;
    }
    request_path.starts_with(cookie_path)
        && (cookie_path.ends_with('/') || request_path[cookie_path.len()..].starts_with('/'))
}

fn default_cookie_path(request_path: &str) -> String {
    if !request_path.starts_with('/') {
        return "/".to_owned();
    }
    match request_path.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(index) => request_path[..index].to_owned(),
    }
}

fn valid_cookie_name(raw: &str) -> bool {
    !raw.is_empty()
        && raw
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(ch))
}

fn valid_cookie_value(raw: &str) -> bool {
    !raw.chars().any(|ch| {
        let code = ch as u32;
        ch == ';' || code < 0x20 || code == 0x7f || (0x80..=0x9f).contains(&code)
    })
}

#[derive(Debug, Clone, Default)]
pub struct TlsSettings {
    pub insecure: bool,
    /// Advertise h2 in the TLS ALPN list. `--no-http2` clears it.
    pub alpn_http2: bool,
    pub ca_cert: Option<PathBuf>,
    pub client_cert: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct ProxyConfig {
    pub uri: Uri,
    pub auth: Option<String>,
}

#[derive(Clone, Default)]
pub struct PinnedResolver {
    pinned: Option<Arc<Vec<SocketAddr>>>,
}

impl Service<Name> for PinnedResolver {
    type Response = std::vec::IntoIter<SocketAddr>;
    type Error = io::Error;
    type Future =
        Pin<Box<dyn Future<Output = std::result::Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        _cx: &mut TaskContext<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, name: Name) -> Self::Future {
        if let Some(addrs) = self.pinned.clone() {
            return Box::pin(async move { Ok(addrs.as_ref().clone().into_iter()) });
        }
        let mut resolver = GaiResolver::new();
        Box::pin(async move {
            let addrs = resolver.call(name).await?;
            Ok(addrs.collect::<Vec<_>>().into_iter())
        })
    }
}

type DirectConnector = HttpsConnector<HttpConnector<PinnedResolver>>;
type ProxiedConnector = HttpsConnector<Tunnel<HttpConnector<PinnedResolver>>>;

#[derive(Clone)]
pub enum Transport {
    Direct(DirectConnector),
    Proxied(ProxiedConnector),
}

impl Service<Uri> for Transport {
    type Response = <DirectConnector as Service<Uri>>::Response;
    type Error = <DirectConnector as Service<Uri>>::Error;
    type Future =
        Pin<Box<dyn Future<Output = std::result::Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::result::Result<(), Self::Error>> {
        match self {
            Self::Direct(connector) => connector.poll_ready(cx),
            Self::Proxied(connector) => connector.poll_ready(cx),
        }
    }

    fn call(&mut self, dst: Uri) -> Self::Future {
        match self {
            Self::Direct(connector) => Box::pin(connector.call(dst)),
            Self::Proxied(connector) => Box::pin(connector.call(dst)),
        }
    }
}

pub type HttpClient = Client<Transport, Full<Bytes>>;

pub struct WorkerState {
    pub stats: WorkerStats,
    pub window: WindowStats,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            stats: WorkerStats::new(),
            window: WindowStats::new(),
        }
    }
}

pub type SharedStats = Arc<Mutex<WorkerState>>;

const SAMPLE_PERIOD: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy)]
pub enum Mode {
    Closed { concurrency: usize },
    Open { rate: u64, workers: usize },
}

#[derive(Clone)]
pub struct Config {
    pub uri: hyper::Uri,
    pub method: Method,
    pub headers: Vec<(String, String)>,
    pub base_headers: HeaderMap,
    pub auth_value: Option<HeaderValue>,
    pub body: Bytes,
    pub timeout: Duration,
    pub duration: Duration,
    /// Wall-clock second when the run started, written into reports.
    pub started_unix: u64,
    pub mode: Mode,
    pub plan: Option<Arc<Plan>>,
    pub http2_only: bool,
    pub tls: TlsSettings,
    pub proxy: Option<ProxyConfig>,
    pub auth: Option<String>,
    pub cookies: Option<Arc<CookieJar>>,
    pub pinned: Vec<SocketAddr>,
    pub ndjson: Option<PathBuf>,
    pub prometheus: Option<SocketAddr>,
    pub prometheus_token: Option<String>,
    pub transport: crate::cli::Transport,
    /// Set by the CLI for the hand-written transports so a Ctrl-C can stop
    /// the workers and still print the partial measurement.
    pub interrupt: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub poisson: bool,
    pub slo: Option<crate::slo::Slo>,
    pub ws: bool,
    pub ws_message: String,
    pub sse: bool,
    /// One entry per --agents item; each entry holds every address the name
    /// resolved to, so a failed first address does not leave the agent unused.
    pub agents: Vec<Vec<SocketAddr>>,
    pub agent_tokens: Vec<String>,
    pub agent_fingerprints: Vec<String>,
}

impl Config {
    /// True when a Ctrl-C can stop the workers without killing the task, so
    /// their counters can still be summarized.
    pub fn interruptible(&self) -> bool {
        self.transport.is_handwritten() || self.ws || self.sse
    }

    pub fn from_cli(cli: &Cli, target: &Target) -> Result<Self> {
        let uri: hyper::Uri = target
            .url
            .as_str()
            .parse()
            .context("target could not be converted to a request URI")?;
        let method = Method::from_bytes(cli.method.as_bytes())
            .with_context(|| format!("invalid HTTP method '{}'", cli.method))?;
        let headers = parse_headers(&cli.headers)?;
        let mut base_headers = HeaderMap::new();
        for (name, value) in &headers {
            let parsed = hyper::header::HeaderName::from_bytes(name.as_bytes())
                .with_context(|| format!("invalid header name '{name}'"))?;
            let parsed_value = HeaderValue::from_str(value)
                .with_context(|| format!("invalid header value for '{name}'"))?;
            base_headers.append(parsed, parsed_value);
        }
        let mode = match cli.rate {
            Some(rate) => Mode::Open {
                rate,
                workers: cli.workers,
            },
            None => Mode::Closed {
                concurrency: cli.concurrency,
            },
        };
        let auth = build_auth(cli, &headers)?;
        let auth_value = match &auth {
            Some(value) => {
                Some(HeaderValue::from_str(value).context("invalid authorization header")?)
            }
            None => None,
        };
        let proxy = cli.proxy.as_deref().map(parse_proxy).transpose()?;
        let has_cookie_header = headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("cookie"));
        let cookies =
            (cli.cookie_jar && !has_cookie_header).then(|| Arc::new(CookieJar::default()));
        let pinned = if proxy.is_some() {
            Vec::new()
        } else {
            target.addrs.clone()
        };
        let plan = match &cli.scenario {
            Some(path) => Some(Arc::new(Plan::load(path, target, cli)?)),
            None => None,
        };
        let duration = plan
            .as_ref()
            .and_then(|plan| plan.ramp.as_ref())
            .map(|ramp| ramp.total())
            .unwrap_or(cli.duration);
        Ok(Self {
            uri,
            method,
            headers,
            base_headers,
            auth_value,
            body: Bytes::from(cli.body.clone().unwrap_or_default()),
            timeout: Duration::from_secs(cli.timeout.max(1)),
            duration,
            started_unix: crate::report::unix_now(),
            mode,
            plan,
            http2_only: cli.http2,
            tls: TlsSettings {
                insecure: cli.insecure,
                alpn_http2: !cli.no_http2,
                ca_cert: cli.ca_cert.clone(),
                client_cert: cli.client_cert.clone(),
                client_key: cli.client_key.clone(),
            },
            proxy,
            auth,
            cookies,
            pinned,
            ndjson: cli.ndjson.as_ref().map(PathBuf::from),
            prometheus: cli.prometheus,
            prometheus_token: cli.prometheus_token.clone().or_else(|| {
                std::env::var("LAT_PROMETHEUS_TOKEN")
                    .ok()
                    .filter(|token| !token.is_empty())
            }),
            transport: cli.transport,
            interrupt: None,
            poisson: cli.poisson && cli.rate.is_some(),
            slo: match cli.slo.as_deref() {
                Some(spec) => {
                    let mut slo = crate::slo::parse(spec, cli.rate_min, cli.rate_max)?;
                    if !cli.unlimited {
                        // The controller writes straight into the rate atomic;
                        // clamp its upper bound so --slo cannot defeat the
                        // 1,000 rps ceiling without --unlimited.
                        slo.max = slo.max.min(crate::limits::MAX_RATE as f64);
                    }
                    Some(slo)
                }
                None => None,
            },
            ws: cli.ws,
            ws_message: cli.ws_message.clone(),
            sse: cli.sse,
            agents: parse_agents(cli.agents.as_deref())?,
            agent_tokens: {
                let mut tokens: Vec<String> = cli
                    .agent_token
                    .as_deref()
                    .map(split_csv)
                    .unwrap_or_default();
                if tokens.is_empty() {
                    if let Ok(token) = std::env::var("LAT_AGENT_TOKEN") {
                        let token = token.trim().to_owned();
                        if !token.is_empty() {
                            tokens.push(token);
                        }
                    }
                }
                tokens
            },
            agent_fingerprints: cli
                .agent_fingerprint
                .as_deref()
                .map(split_csv)
                .unwrap_or_default(),
        })
    }

    pub fn mode_label(&self) -> String {
        let base = match self.mode {
            Mode::Closed { concurrency } => {
                let ramp_max = self
                    .plan
                    .as_ref()
                    .and_then(|plan| plan.ramp.as_ref())
                    .map(|ramp| ramp.max_target() as usize)
                    .unwrap_or(0);
                if ramp_max > concurrency {
                    format!("closed-loop, up to {ramp_max} connections")
                } else {
                    format!("closed-loop, {concurrency} connections")
                }
            }
            Mode::Open { rate, workers } => format!("open-loop, {rate} rps, {workers} workers"),
        };
        match &self.plan {
            Some(plan) => format!("{base}, scenario '{}'", plan.name),
            None => base,
        }
    }

    pub fn protocol_label(&self) -> &'static str {
        if self.http2_only {
            "http/2"
        } else {
            "auto (ALPN-aware)"
        }
    }
}

fn build_auth(cli: &Cli, headers: &[(String, String)]) -> Result<Option<String>> {
    if headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    {
        return Ok(None);
    }
    if let Some(token) = &cli.bearer {
        if token.trim().is_empty() {
            bail!("--bearer needs a non-empty token");
        }
        return Ok(Some(format!("Bearer {}", token.trim())));
    }
    if let Some(credentials) = &cli.basic {
        let (user, password) = credentials
            .split_once(':')
            .context("--basic expects USER:PASS")?;
        if user.is_empty() || password.is_empty() {
            bail!("--basic needs a non-empty user and password");
        }
        let encoded = base64::engine::general_purpose::STANDARD.encode(credentials);
        return Ok(Some(format!("Basic {encoded}")));
    }
    Ok(None)
}

fn split_csv(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_agents(raw: Option<&str>) -> Result<Vec<Vec<SocketAddr>>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut agents = Vec::new();
    for entry in split_csv(raw) {
        let resolved: Vec<SocketAddr> = entry
            .to_socket_addrs()
            .with_context(|| format!("cannot resolve agent '{entry}'"))?
            .collect();
        if resolved.is_empty() {
            bail!("agent '{entry}' has no usable address");
        }
        agents.push(resolved);
    }
    Ok(agents)
}

fn parse_proxy(raw: &str) -> Result<ProxyConfig> {
    // Never echo the raw value: it may carry user:password credentials.
    let url = Url::parse(raw).context("invalid proxy URL")?;
    if url.scheme() != "http" {
        bail!(
            "only http:// CONNECT proxies are supported, got '{}'",
            url.scheme()
        );
    }
    let host = url.host_str().context("proxy URL has no host")?;
    let host = match host.parse::<std::net::Ipv6Addr>() {
        Ok(_) => format!("[{host}]"),
        Err(_) => host.to_owned(),
    };
    let port = url.port_or_known_default().unwrap_or(8080);
    let uri: Uri = format!("http://{host}:{port}")
        .parse()
        .context("proxy address could not be converted to a URI")?;
    let auth = if url.username().is_empty() {
        None
    } else {
        let password = url.password().unwrap_or_default();
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{password}", url.username()));
        Some(format!("Basic {encoded}"))
    };
    Ok(ProxyConfig { uri, auth })
}

fn parse_headers(raw: &[String]) -> Result<Vec<(String, String)>> {
    let mut headers = Vec::with_capacity(raw.len());
    for header in raw {
        let (name, value) = header
            .split_once(':')
            .context("invalid header: expected 'Name: value'")?;
        let name = name.trim();
        if name.is_empty() {
            bail!("invalid header: empty name");
        }
        // Drop exactly the single optional space after the colon; do not
        // rewrite the value itself.
        let value = value.strip_prefix(' ').unwrap_or(value);
        headers.push((name.to_owned(), value.to_owned()));
    }
    Ok(headers)
}

pub fn build_client(cfg: &Config) -> Result<HttpClient> {
    let pinned = if cfg.proxy.is_some() || cfg.pinned.is_empty() {
        None
    } else {
        Some(Arc::new(cfg.pinned.clone()))
    };
    let mut http = HttpConnector::new_with_resolver(PinnedResolver { pinned });
    http.enforce_http(false);
    http.set_nodelay(true);
    http.set_connect_timeout(Some(Duration::from_secs(10)));

    let transport = match &cfg.proxy {
        Some(proxy) => {
            let mut tunnel = Tunnel::new(proxy.uri.clone(), http);
            if let Some(auth) = &proxy.auth {
                let value = HeaderValue::from_str(auth).context("invalid proxy credentials")?;
                tunnel = tunnel.with_auth(value);
            }
            Transport::Proxied(wrap_tls(&cfg.tls, tunnel, cfg.http2_only)?)
        }
        None => Transport::Direct(wrap_tls(&cfg.tls, http, cfg.http2_only)?),
    };

    Ok(Client::builder(TokioExecutor::new())
        .pool_max_idle_per_host(256)
        .pool_idle_timeout(Duration::from_secs(30))
        .http2_only(cfg.http2_only)
        .build(transport))
}

fn wrap_tls<C>(tls: &TlsSettings, connector: C, http2_only: bool) -> Result<HttpsConnector<C>>
where
    C: Service<Uri> + Clone + Send + 'static,
    C::Response: Connection + hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
    C::Error: Into<BoxError>,
    C::Future: Send + 'static,
{
    let builder = HttpsConnectorBuilder::new()
        .with_tls_config(build_tls_config(tls)?)
        .https_or_http();
    Ok(if http2_only {
        builder.enable_http2().wrap_connector(connector)
    } else if tls.alpn_http2 {
        builder.enable_all_versions().wrap_connector(connector)
    } else {
        builder.enable_http1().wrap_connector(connector)
    })
}

pub(crate) fn tls_client_config(tls: &TlsSettings) -> Result<rustls::ClientConfig> {
    build_tls_config(tls)
}

fn build_tls_config(tls: &TlsSettings) -> Result<rustls::ClientConfig> {
    let mut roots = RootCertStore::empty();
    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }
    if let Some(path) = &tls.ca_cert {
        for cert in CertificateDer::pem_file_iter(path)
            .with_context(|| format!("could not open CA bundle {}", path.display()))?
        {
            roots
                .add(cert.context("invalid certificate in the CA bundle")?)
                .context("the CA bundle contains an unusable certificate")?;
        }
    }

    let builder = if tls.insecure {
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerifier))
    } else {
        rustls::ClientConfig::builder().with_root_certificates(roots)
    };

    let config = match (&tls.client_cert, &tls.client_key) {
        (Some(cert_path), Some(key_path)) => {
            let certs = load_certs(cert_path)?;
            let key = load_key(key_path)?;
            builder
                .with_client_auth_cert(certs, key)
                .context("client certificate and key do not form a valid pair")?
        }
        _ => builder.with_no_client_auth(),
    };
    Ok(config)
}

fn load_certs(path: &PathBuf) -> Result<Vec<CertificateDer<'static>>> {
    CertificateDer::pem_file_iter(path)
        .with_context(|| format!("could not open certificate {}", path.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("could not parse {}", path.display()))
}

fn load_key(path: &PathBuf) -> Result<PrivateKeyDer<'static>> {
    PrivateKeyDer::from_pem_file(path)
        .with_context(|| format!("could not parse {}", path.display()))
}

#[derive(Debug)]
struct NoVerifier;

impl ServerCertVerifier for NoVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn make_request(
    cfg: &Config,
    step: Option<&RequestTemplate>,
    row: Option<&BTreeMap<String, String>>,
    vars: &crate::capture::Vars,
) -> Result<Request<Full<Bytes>>> {
    let (method, uri, body) = match step {
        Some(step) => {
            let uri = scenario::render_path_with(&step.uri, row, vars);
            if let Some(plan) = &cfg.plan {
                scenario::validate_rendered(&uri, &plan.base)?;
            }
            (
                step.method.clone(),
                uri,
                Bytes::from(scenario::render_with(&step.body, row, vars)),
            )
        }
        None => (cfg.method.clone(), String::new(), cfg.body.clone()),
    };
    let mut request = if step.is_some() {
        Request::builder().method(method).uri(uri.as_str())
    } else {
        Request::builder().method(method).uri(cfg.uri.clone())
    }
    .body(Full::new(body))
    .context("rendered request is not valid")?;

    // The base header map is parsed once when the config is built; cloning it
    // is cheaper than re-parsing every name and value on each request.
    if !cfg.base_headers.is_empty() {
        *request.headers_mut() = cfg.base_headers.clone();
    }
    if let Some(step) = step {
        for (name, value) in &step.headers {
            let parsed = hyper::header::HeaderName::from_bytes(name.as_bytes())
                .with_context(|| format!("invalid header name '{name}'"))?;
            let rendered = scenario::render_with(value, row, vars);
            let parsed_value = HeaderValue::from_str(&rendered)
                .with_context(|| format!("invalid header value for '{name}'"))?;
            request.headers_mut().insert(parsed, parsed_value);
        }
    }
    if let Some(auth) = &cfg.auth_value {
        request.headers_mut().insert(AUTHORIZATION, auth.clone());
    }
    if let Some(jar) = &cfg.cookies {
        let cookie_uri = if step.is_some() {
            cookie_context(&cfg.uri, uri.as_str())
        } else {
            cfg.uri.clone()
        };
        if let Some(cookie) = jar.request_header(&cookie_uri) {
            if let Ok(value) = HeaderValue::from_str(&cookie) {
                request.headers_mut().insert(COOKIE, value);
            }
        }
    }
    Ok(request)
}

enum Outcome {
    Success {
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
    },
    /// The exchange completed but the step's `expect` rules rejected the response.
    CheckFailed {
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
    },
    /// The run window ended while the request was in flight. This is not a
    /// transport failure and must not count as one.
    OutOfTime,
    /// The client could not build the request (a scenario or capture bug), so
    /// the server never saw it. Count it as a check failure, never as a
    /// transport failure.
    RequestError,
    /// The response arrived, but a capture rule could not extract its value.
    /// The exchange still counts as completed, with its own counter so it does
    /// not inflate `checks_failed`.
    CaptureFailed {
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
    },
    Failure,
}

fn interval_errors(total: u64, previous: u64) -> u64 {
    total.saturating_sub(previous)
}

async fn do_request(
    client: &HttpClient,
    cfg: &Config,
    step: Option<&RequestTemplate>,
    row: Option<&BTreeMap<String, String>>,
    vars: &mut crate::capture::Vars,
    end: Instant,
) -> Outcome {
    let started = Instant::now();
    let remaining = end.saturating_duration_since(started);
    if remaining.is_zero() {
        return Outcome::OutOfTime;
    }
    let budget = cfg.timeout.min(remaining);
    let deadline = started
        .checked_add(budget)
        .unwrap_or_else(|| started + crate::guard::MAX_TIMEOUT);
    let request = match make_request(cfg, step, row, vars) {
        Ok(request) => request,
        Err(_) => return Outcome::RequestError,
    };
    let request_uri = cfg
        .cookies
        .as_ref()
        .map(|_| cookie_context(&cfg.uri, &request.uri().to_string()));
    let response = tokio::time::timeout(budget, client.request(request)).await;

    let response = match response {
        Ok(Ok(response)) => response,
        _ if Instant::now() >= end => return Outcome::OutOfTime,
        _ => return Outcome::Failure,
    };

    let ttfb = started.elapsed();
    let status = response.status();
    if let (Some(jar), Some(uri)) = (&cfg.cookies, &request_uri) {
        jar.store(response.headers(), uri);
    }

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return if Instant::now() >= end {
            Outcome::OutOfTime
        } else {
            Outcome::Failure
        };
    }
    let expect = step.and_then(|step| step.expect.as_ref());
    let captures = step.map(|step| step.captures.as_slice()).unwrap_or(&[]);
    let need_body = expect.is_some_and(|expect| expect.needs_body()) || !captures.is_empty();
    let capture = need_body.then_some(crate::check::CHECK_BODY_LIMIT);
    let header_snapshot = if captures.is_empty() {
        None
    } else {
        Some(response.headers().clone())
    };
    match tokio::time::timeout(remaining, drain_body(response.into_body(), capture)).await {
        Ok(Ok((bytes, captured))) => {
            let latency = started.elapsed();
            let truncated = captured
                .as_ref()
                .is_some_and(|body| bytes > body.len() as u64);
            if let (Some(expect), Some(body)) = (expect, captured.as_deref()) {
                if let Err(reason) = expect.check(status.as_u16(), body) {
                    let reason = if truncated {
                        reason.context("the response body was truncated at the 1 MiB check limit")
                    } else {
                        reason
                    };
                    note_check_failure(step.map(|step| step.name.as_str()), &reason);
                    return Outcome::CheckFailed {
                        status: status.as_u16(),
                        latency,
                        ttfb,
                        bytes,
                    };
                }
            }
            if !captures.is_empty() {
                let empty = hyper::HeaderMap::new();
                let headers = header_snapshot.as_ref().unwrap_or(&empty);
                let body = captured.as_deref().unwrap_or(&[]);
                let mut parsed: Option<serde_json::Value> = None;
                for capture in captures {
                    match capture.extract_with(headers, body, &mut parsed) {
                        Ok(value) => {
                            vars.insert(capture.name.clone(), value);
                        }
                        Err(reason) => {
                            note_check_failure(step.map(|step| step.name.as_str()), &reason);
                            return Outcome::CaptureFailed {
                                status: status.as_u16(),
                                latency,
                                ttfb,
                                bytes,
                            };
                        }
                    }
                }
            }
            Outcome::Success {
                status: status.as_u16(),
                latency,
                ttfb,
                bytes,
            }
        }
        _ if Instant::now() >= end => Outcome::OutOfTime,
        _ => Outcome::Failure,
    }
}

/// Report the first few validation failures without flooding stderr.
fn note_check_failure(step: Option<&str>, reason: &anyhow::Error) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static REPORTED: AtomicUsize = AtomicUsize::new(0);
    let seen = REPORTED.fetch_add(1, Ordering::Relaxed);
    if seen < 3 {
        let step = step.unwrap_or("request");
        if !quiet() {
            eprintln!("lat: check failed on {step}: {reason:#}");
        }
    }
}

async fn drain_body(
    mut body: Incoming,
    capture: Option<usize>,
) -> Result<(u64, Option<Vec<u8>>), hyper::Error> {
    let mut bytes = 0u64;
    let mut kept: Option<Vec<u8>> = capture.map(|_| Vec::new());
    let limit = capture.unwrap_or(0);
    while let Some(frame) = body.frame().await {
        let frame = frame?;
        if let Some(data) = frame.data_ref() {
            bytes += data.len() as u64;
            if let Some(buffer) = kept.as_mut() {
                let room = limit.saturating_sub(buffer.len());
                if room > 0 {
                    let take = room.min(data.len());
                    buffer.extend_from_slice(&data[..take]);
                }
            }
        }
    }
    Ok((bytes, kept))
}

fn record(
    state: &SharedStats,
    outcome: Outcome,
    queue_delay: Duration,
    step: Option<usize>,
    step_slots: &[Mutex<StepStats>],
    measured: bool,
) {
    if !measured || matches!(outcome, Outcome::OutOfTime) {
        return;
    }
    let mut state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let failed_check = matches!(outcome, Outcome::CheckFailed { .. });
    let failed_capture = matches!(outcome, Outcome::CaptureFailed { .. });
    match outcome {
        Outcome::Success {
            status,
            latency,
            ttfb,
            bytes,
        }
        | Outcome::CheckFailed {
            status,
            latency,
            ttfb,
            bytes,
        }
        | Outcome::CaptureFailed {
            status,
            latency,
            ttfb,
            bytes,
        } => {
            let corrected = latency + queue_delay;
            if failed_check {
                state.stats.record_check_failure(
                    status,
                    latency,
                    ttfb,
                    bytes,
                    corrected,
                    queue_delay,
                );
            } else {
                state
                    .stats
                    .record_success(status, latency, ttfb, bytes, corrected, queue_delay);
            }
            if failed_capture {
                state.stats.capture_errors = state.stats.capture_errors.saturating_add(1);
            }
            state.window.record_success(latency, corrected, queue_delay);
            if let Some(entry) = step.and_then(|index| step_slots.get(index)) {
                let mut entry = entry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if failed_check {
                    entry.record_check_failure(status, latency, ttfb, bytes);
                } else {
                    entry.record_success(status, latency, ttfb, bytes);
                    if failed_capture {
                        entry.capture_errors = entry.capture_errors.saturating_add(1);
                    }
                }
            }
        }
        Outcome::OutOfTime => {}
        Outcome::RequestError => {
            state.stats.checks_failed = state.stats.checks_failed.saturating_add(1);
            if let Some(entry) = step.and_then(|index| step_slots.get(index)) {
                entry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .checks_failed += 1;
            }
        }
        Outcome::Failure => {
            state.stats.record_failure();
            state.window.record_failure();
            if let Some(entry) = step.and_then(|index| step_slots.get(index)) {
                entry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .record_failure();
            }
        }
    }
}

fn collect_step_stats(slots: &[Mutex<StepStats>], plan: &Plan) -> Vec<(String, StepStats)> {
    plan.steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let stats = slots
                .get(index)
                .map(|slot| {
                    slot.lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone()
                })
                .unwrap_or_default();
            (step.name.clone(), stats)
        })
        .collect()
}

fn step_summary(name: &str, stats: &StepStats, elapsed: Duration) -> StepSummary {
    // Every step is eligible for the whole run (the plan picks by weight), so
    // the run-wide elapsed is the correct denominator for a step's rps.
    let seconds = elapsed.as_secs_f64().max(1e-9);
    StepSummary {
        name: name.to_owned(),
        attempted: stats.attempted,
        completed: stats.completed,
        errors: stats.transport_errors,
        http_errors: stats.http_errors,
        ok: stats.ok,
        checks_failed: stats.checks_failed,
        capture_errors: stats.capture_errors,
        bytes: stats.bytes,
        rps: stats.completed as f64 / seconds,
        latency_ms: Percentiles::from_hist_us(&stats.latency_us),
        ttfb_ms: Percentiles::from_hist_us(&stats.ttfb_us),
    }
}

fn collect(workers: &[SharedStats]) -> (WorkerStats, WindowStats) {
    let mut stats = WorkerStats::new();
    let mut window = WindowStats::new();
    for worker in workers {
        // Clone the cumulative stats under the lock, then merge outside it so
        // the workers are not blocked while four histograms are added.
        let (snapshot, window_snapshot) = {
            let mut state = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let window_snapshot = state.window.clone();
            state.window.reset();
            (state.stats.clone(), window_snapshot)
        };
        stats.merge_ref(&snapshot);
        window.merge(&window_snapshot);
    }
    (stats, window)
}

/// Writes an NDJSON sample on a blocking thread so a slow disk never stalls the
/// async sampler.
async fn publish_sample(sink: Arc<LiveSink>, summary: Summary, sample: Sample) {
    let _ = tokio::task::spawn_blocking(move || sink.publish(&summary, &sample)).await;
}

async fn sampler(
    workers: Vec<SharedStats>,
    dropped: Arc<AtomicU64>,
    measure_start: Instant,
    progress: Option<watch::Sender<Summary>>,
    sink: Arc<LiveSink>,
    keep_blobs: bool,
    mut stop: oneshot::Receiver<()>,
) -> Vec<SampleBlob> {
    let mut ticker = tokio::time::interval(SAMPLE_PERIOD);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    ticker.tick().await;

    let mut samples = Vec::new();
    let mut previous_completed = 0u64;
    let mut previous_errors = 0u64;
    let mut previous_second = 0.0f64;

    loop {
        tokio::select! {
            _ = ticker.tick() => {
                if Instant::now() < measure_start {
                    continue;
                }
                let (stats, window) = collect(&workers);
                let elapsed = Instant::now().saturating_duration_since(measure_start);
                let second = elapsed.as_secs_f64();
                let summary = summarize(stats, elapsed, dropped.load(Ordering::Relaxed));
                let span = (second - previous_second).max(1e-9);
                let interval = Percentiles::from_hist_us(&window.latency_us);
                let corrected = Percentiles::from_hist_us(&window.corrected_us);
                let sample = Sample {
                    second,
                    completed: summary.completed,
                    rps: summary.completed.saturating_sub(previous_completed) as f64 / span,
                    errors: interval_errors(summary.transport_errors, previous_errors),
                    p50_ms: interval.p50,
                    p99_ms: interval.p99,
                    corrected_p50_ms: corrected.p50,
                    corrected_p99_ms: corrected.p99,
                };
                previous_completed = summary.completed;
                previous_errors = summary.transport_errors;
                previous_second = second;
                let (blob_latency, blob_corrected) = if keep_blobs {
                    (
                        hist_encode(&window.latency_us),
                        hist_encode(&window.corrected_us),
                    )
                } else {
                    (Vec::new(), Vec::new())
                };
                let blob = SampleBlob {
                    sample,
                    latency: blob_latency,
                    corrected: blob_corrected,
                };
                publish_sample(sink.clone(), summary.clone(), blob.sample.clone()).await;
                samples.push(blob);
                if let Some(tx) = &progress {
                    let _ = tx.send(summary);
                }
            }
            _ = &mut stop => {
                let elapsed = Instant::now().saturating_duration_since(measure_start);
                let second = elapsed.as_secs_f64();
                if second > previous_second {
                    let (stats, window) = collect(&workers);
                    let summary = summarize(stats, elapsed, dropped.load(Ordering::Relaxed));
                    let span = (second - previous_second).max(1e-9);
                    let interval = Percentiles::from_hist_us(&window.latency_us);
                    let corrected = Percentiles::from_hist_us(&window.corrected_us);
                    let sample = Sample {
                        second,
                        completed: summary.completed,
                        rps: summary.completed.saturating_sub(previous_completed) as f64 / span,
                        errors: interval_errors(summary.transport_errors, previous_errors),
                        p50_ms: interval.p50,
                        p99_ms: interval.p99,
                        corrected_p50_ms: corrected.p50,
                        corrected_p99_ms: corrected.p99,
                    };
                    let (blob_latency, blob_corrected) = if keep_blobs {
                        (
                            hist_encode(&window.latency_us),
                            hist_encode(&window.corrected_us),
                        )
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    let blob = SampleBlob {
                        sample,
                        latency: blob_latency,
                        corrected: blob_corrected,
                    };
                    publish_sample(sink.clone(), summary.clone(), blob.sample.clone()).await;
                    samples.push(blob);
                }
                break;
            }
        }
    }

    samples
}

pub struct RunData {
    pub summary: Summary,
    pub stats: WorkerStats,
    pub steps: Vec<(String, StepStats)>,
    pub timeline: Vec<SampleBlob>,
}

pub async fn run(
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
) -> Result<Summary> {
    Ok(run_data(cfg, deadline, progress, false).await?.summary)
}

fn process_nonce() -> u64 {
    use std::sync::OnceLock;
    static NONCE: OnceLock<u64> = OnceLock::new();
    *NONCE.get_or_init(|| {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        nanos ^ ((u64::from(std::process::id())) << 32)
    })
}

/// Mixes the process nonce and a worker index into a seed, so shards and agent
/// processes do not draw the same "random" arrivals.
fn mixed_seed(base: u64, index: usize) -> u64 {
    let mut x = base ^ process_nonce() ^ (index as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Sleeps until `target` with sub-millisecond precision: coarse sleep first,
/// then a short spin. Windows timers round a 200 us sleep up to ~1 ms, which
/// turns a 5,000 rps open-loop schedule into visible 5-request bursts.
async fn sleep_until(target: Instant) {
    loop {
        let now = Instant::now();
        if now >= target {
            return;
        }
        let left = target - now;
        if left > Duration::from_millis(1) {
            tokio::time::sleep(left - Duration::from_millis(1)).await;
            continue;
        }
        tokio::task::yield_now().await;
        let spin_until = Instant::now() + Duration::from_micros(200);
        while Instant::now() < target && Instant::now() < spin_until {
            std::hint::spin_loop();
        }
    }
}

/// Aborts spawned tasks when the group is dropped, so a cancelled run cannot
/// leave workers, the sampler or a listener running behind the caller's back.
struct TaskGroup<T>(Vec<tokio::task::JoinHandle<T>>);

impl<T> TaskGroup<T> {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn push(&mut self, handle: tokio::task::JoinHandle<T>) {
        self.0.push(handle);
    }

    fn take(&mut self) -> Vec<tokio::task::JoinHandle<T>> {
        std::mem::take(&mut self.0)
    }

    fn abort(&mut self) {
        for handle in self.0.drain(..) {
            handle.abort();
        }
    }
}

impl<T> Drop for TaskGroup<T> {
    fn drop(&mut self) {
        for handle in &self.0 {
            handle.abort();
        }
    }
}

pub async fn run_data(
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
    keep_blobs: bool,
) -> Result<RunData> {
    if !cfg.agents.is_empty() {
        let agents = cfg.agents.clone();
        let tokens = cfg.agent_tokens.clone();
        let fingerprints = cfg.agent_fingerprints.clone();
        return crate::agent::run(cfg, agents, tokens, fingerprints, progress).await;
    }
    if cfg.transport == crate::cli::Transport::Raw {
        return run_raw(cfg, deadline, progress).await;
    }
    if cfg.transport == crate::cli::Transport::Fast {
        return run_fast(cfg, deadline, progress).await;
    }
    if cfg.ws {
        return run_ws(cfg, deadline, progress).await;
    }
    let client = build_client(&cfg)?;
    if cfg.sse {
        return run_sse(client, cfg, deadline, progress).await;
    }
    let started = Instant::now();

    let sink = Arc::new(LiveSink::default());
    if let Some(path) = &cfg.ndjson {
        let file = crate::paths::create_private(path)
            .with_context(|| format!("could not create the NDJSON stream at {}", path.display()))?;
        sink.attach(file);
    }
    let prometheus_task = match cfg.prometheus {
        Some(addr) => {
            if !addr.ip().is_loopback() {
                bail!("--prometheus must bind to a loopback address");
            }
            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("cannot bind the metrics endpoint to {addr}"))?;
            let mut group = TaskGroup::new();
            group.push(tokio::spawn(crate::prometheus::serve(
                listener,
                sink.clone(),
                cfg.prometheus_token.clone(),
            )));
            Some(group)
        }
        None => None,
    };
    let dropped = Arc::new(AtomicU64::new(0));
    let plan = cfg.plan.clone();
    let warmup = plan.as_ref().map(|plan| plan.warmup).unwrap_or_default();
    let measure_start = started + warmup;
    // An external deadline shortens the window; a deadline that is already in
    // the past (a caller that passes `Instant::now()` as "no deadline") leaves
    // the configured duration intact.
    let configured_end = measure_start
        .checked_add(cfg.duration)
        .unwrap_or_else(|| measure_start + crate::guard::MAX_DURATION);
    let end = if deadline > measure_start {
        deadline.min(configured_end)
    } else {
        configured_end
    };

    let worker_count = match cfg.mode {
        Mode::Closed { concurrency } => {
            let ramp_max = plan
                .as_ref()
                .and_then(|plan| plan.ramp.as_ref())
                .map(|ramp| ramp.max_target() as usize)
                .unwrap_or(0);
            concurrency.max(ramp_max).max(1)
        }
        Mode::Open { workers, .. } => workers.max(1),
    };
    let workers: Vec<SharedStats> = (0..worker_count)
        .map(|_| Arc::new(Mutex::new(WorkerState::new())))
        .collect();
    // One shared accumulator per scenario step. Before this, every worker held
    // a full copy (four histograms) for every step it touched, so memory grew
    // as steps x workers x 4.
    let step_slots: Arc<Vec<Mutex<StepStats>>> = Arc::new(
        plan.as_ref()
            .map(|plan| {
                plan.steps
                    .iter()
                    .map(|_| Mutex::new(StepStats::new()))
                    .collect()
            })
            .unwrap_or_default(),
    );

    let (stop_tx, stop_rx) = oneshot::channel();
    let mut sampler_group = TaskGroup::new();
    sampler_group.push(tokio::spawn(sampler(
        workers.clone(),
        dropped.clone(),
        measure_start,
        progress.clone(),
        sink.clone(),
        keep_blobs,
        stop_rx,
    )));

    let mut workers_group: TaskGroup<()> = TaskGroup::new();
    match cfg.mode {
        Mode::Closed { .. } => {
            for (index, stats) in workers.iter().enumerate() {
                // Under HTTP/2 the pool would collapse every worker onto one
                // connection; give each worker its own pool so `-c` keeps
                // meaning "connections" and streams never starve each other.
                let worker_client = if cfg.http2_only {
                    build_client(&cfg)?
                } else {
                    client.clone()
                };
                workers_group.push(tokio::spawn(closed_worker(
                    worker_client,
                    cfg.clone(),
                    end,
                    measure_start,
                    index,
                    stats.clone(),
                    step_slots.clone(),
                )));
            }
        }
        Mode::Open { rate, .. } => {
            let adaptive_rate = cfg
                .slo
                .as_ref()
                .map(|_| Arc::new(AtomicU64::new((rate as f64 * 1000.0).round() as u64)));
            let controller = match (&cfg.slo, &adaptive_rate) {
                (Some(slo), Some(handle)) => Some(tokio::spawn(crate::slo::control(
                    slo.clone(),
                    handle.clone(),
                    workers.clone(),
                    measure_start,
                    end,
                    dropped.clone(),
                ))),
                _ => None,
            };
            let (tx, rx) = async_channel::bounded::<Instant>(20_000);
            for (index, stats) in workers.iter().enumerate() {
                workers_group.push(tokio::spawn(open_worker(
                    client.clone(),
                    cfg.clone(),
                    rx.clone(),
                    stats.clone(),
                    measure_start,
                    end,
                    index,
                    step_slots.clone(),
                )));
            }
            drop(rx);
            feed_open_loop(
                tx,
                cfg.clone(),
                started,
                measure_start,
                end,
                dropped.clone(),
                adaptive_rate,
            )
            .await;
            if let Some(task) = controller {
                // Keep the controller in the group so cancellation aborts it
                // instead of detaching a task that keeps adjusting the rate.
                workers_group.push(task);
            }
        }
    };

    let mut handles = workers_group.take();
    while let Some(handle) = handles.pop() {
        if let Err(error) = handle.await {
            for rest in handles.drain(..) {
                rest.abort();
            }
            return Err(error).context("a worker task panicked");
        }
    }
    let _ = stop_tx.send(());
    let timeline = match sampler_group.take().into_iter().next() {
        Some(handle) => handle.await.unwrap_or_default(),
        None => Vec::new(),
    };

    let elapsed = Instant::now().saturating_duration_since(measure_start);
    let (stats, _) = collect(&workers);
    let steps = match &plan {
        Some(plan) => collect_step_stats(&step_slots, plan),
        None => Vec::new(),
    };
    let mut summary = summarize(stats.clone(), elapsed, dropped.load(Ordering::Relaxed));
    summary.timeline = timeline.iter().map(|blob| blob.sample.clone()).collect();
    summary.steps = steps
        .iter()
        .map(|(name, step)| step_summary(name, step, elapsed))
        .collect();
    if let Some(tx) = &progress {
        let _ = tx.send(summary.clone());
    }
    sink.finish(&summary);
    if let Some(mut task) = prometheus_task {
        task.abort();
    }
    Ok(RunData {
        summary,
        stats,
        steps,
        timeline,
    })
}

async fn run_fast(
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
) -> Result<RunData> {
    if let Mode::Open { .. } = cfg.mode {
        bail!("--transport fast runs in closed-loop mode only; drop --rate");
    }
    let endpoint = Arc::new(crate::rawio::build(&cfg)?);
    let started = Instant::now();
    let configured_end = started
        .checked_add(cfg.duration)
        .unwrap_or_else(|| started + crate::guard::MAX_DURATION);
    let end = if deadline > started {
        deadline.min(configured_end)
    } else {
        configured_end
    };
    let workers = match cfg.mode {
        Mode::Closed { concurrency } => concurrency.max(1),
        Mode::Open { .. } => bail!("--transport fast runs in closed-loop mode only; drop --rate"),
    };
    let mut group = TaskGroup::new();
    for _ in 0..workers {
        group.push(tokio::spawn(crate::rawio::worker_fast(
            endpoint.clone(),
            cfg.timeout,
            end,
            cfg.interrupt.clone(),
        )));
    }
    finish_transport(started, progress.as_ref(), group, "fast").await
}

/// Shared teardown for the single-transport modes: join the workers, merge
/// their counters, summarize, publish and return a timeline-free RunData.
async fn finish_transport(
    started: Instant,
    progress: Option<&watch::Sender<Summary>>,
    mut group: TaskGroup<WorkerStats>,
    kind: &str,
) -> Result<RunData> {
    let mut stats = WorkerStats::new();
    for handle in group.take() {
        let partial = handle
            .await
            .with_context(|| format!("a {kind} worker panicked"))?;
        stats.merge(partial);
    }
    let elapsed = Instant::now().saturating_duration_since(started);
    let summary = summarize(stats.clone(), elapsed, 0);
    if let Some(tx) = progress {
        let _ = tx.send(summary.clone());
    }
    Ok(RunData {
        summary,
        stats,
        steps: Vec::new(),
        timeline: Vec::new(),
    })
}

async fn run_raw(
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
) -> Result<RunData> {
    let endpoint = Arc::new(crate::rawio::build(&cfg)?);
    let started = Instant::now();
    let configured_end = started
        .checked_add(cfg.duration)
        .unwrap_or_else(|| started + crate::guard::MAX_DURATION);
    let end = if deadline > started {
        deadline.min(configured_end)
    } else {
        configured_end
    };
    let workers = match cfg.mode {
        Mode::Closed { concurrency } => concurrency.max(1),
        Mode::Open { .. } => bail!("--transport raw runs in closed-loop mode only; drop --rate"),
    };
    let mut group = TaskGroup::new();
    for _ in 0..workers {
        group.push(tokio::spawn(crate::rawio::worker(
            endpoint.clone(),
            cfg.timeout,
            end,
            cfg.interrupt.clone(),
        )));
    }
    finish_transport(started, progress.as_ref(), group, "raw").await
}

async fn run_ws(
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
) -> Result<RunData> {
    let started = Instant::now();
    let configured_end = started
        .checked_add(cfg.duration)
        .unwrap_or_else(|| started + crate::guard::MAX_DURATION);
    let end = if deadline > started {
        deadline.min(configured_end)
    } else {
        configured_end
    };
    let workers = match cfg.mode {
        Mode::Closed { concurrency } => concurrency.max(1),
        Mode::Open { .. } => bail!("--ws runs in closed-loop mode only; drop --rate"),
    };
    let url = cfg.uri.to_string();
    let host = cfg
        .uri
        .host()
        .context("--ws needs a target host")?
        .to_owned();
    let pin = cfg
        .pinned
        .first()
        .copied()
        .context("--ws needs a resolved target address")?;
    let ws_target = Arc::new(crate::wsio::Target {
        url,
        host,
        pin,
        secure: cfg.uri.scheme_str() == Some("wss"),
        tls: cfg.tls.clone(),
        headers: cfg.headers.clone(),
        auth: cfg.auth.clone(),
    });
    let payload = Arc::new(cfg.ws_message.clone());
    let mut group = TaskGroup::new();
    for _ in 0..workers {
        group.push(tokio::spawn(crate::wsio::worker(
            ws_target.clone(),
            payload.clone(),
            cfg.timeout,
            end,
            cfg.interrupt.clone(),
        )));
    }
    finish_transport(started, progress.as_ref(), group, "ws").await
}

async fn run_sse(
    client: HttpClient,
    cfg: Arc<Config>,
    deadline: Instant,
    progress: Option<watch::Sender<Summary>>,
) -> Result<RunData> {
    let started = Instant::now();
    let configured_end = started
        .checked_add(cfg.duration)
        .unwrap_or_else(|| started + crate::guard::MAX_DURATION);
    let end = if deadline > started {
        deadline.min(configured_end)
    } else {
        configured_end
    };
    let workers = match cfg.mode {
        Mode::Closed { concurrency } => concurrency.max(1),
        Mode::Open { .. } => bail!("--sse runs in closed-loop mode only; drop --rate"),
    };
    let mut group = TaskGroup::new();
    for _ in 0..workers {
        group.push(tokio::spawn(sse_worker(
            client.clone(),
            cfg.clone(),
            end,
            cfg.interrupt.clone(),
        )));
    }
    finish_transport(started, progress.as_ref(), group, "sse").await
}

async fn sse_worker(
    client: HttpClient,
    cfg: Arc<Config>,
    end: Instant,
    stop: Option<Arc<std::sync::atomic::AtomicBool>>,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    let vars = crate::capture::Vars::new();
    let mut backoff = Duration::from_millis(100);
    'streams: while Instant::now() < end {
        if stop
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            break;
        }
        let mut request = match make_request(&cfg, None, None, &vars) {
            Ok(request) => request,
            Err(_) => {
                stats.record_failure();
                continue;
            }
        };
        request.headers_mut().insert(
            hyper::header::ACCEPT,
            hyper::header::HeaderValue::from_static("text/event-stream"),
        );
        let response = match tokio::time::timeout(cfg.timeout, client.request(request)).await {
            Ok(Ok(response)) => response,
            _ => {
                stats.record_failure();
                continue;
            }
        };
        let status = response.status().as_u16();
        let mut body = response.into_body();
        let mut events = crate::sse::Events::new();
        let mut found = Vec::new();
        let mut last = Instant::now();
        let mut healthy = false;
        loop {
            let now = Instant::now();
            if now >= end
                || stop
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                break 'streams;
            }
            let wait = end.saturating_duration_since(now);
            match tokio::time::timeout(wait, body.frame()).await {
                Ok(Some(Ok(frame))) => {
                    let chunk = match frame.into_data() {
                        Ok(data) => data,
                        Err(_) => Bytes::new(),
                    };
                    events.push(&chunk, &mut found);
                    for bytes in &found {
                        healthy = true;
                        let at = Instant::now();
                        stats.record_raw_success(status, at.duration_since(last), *bytes as u64);
                        last = at;
                    }
                }
                _ => break,
            }
        }
        // A stream that delivered at least one event proves the endpoint is
        // healthy, so the next reconnect starts from the small delay again.
        if healthy {
            backoff = Duration::from_millis(100);
        }
        // Reconnect with exponential backoff so a refusing or flapping
        // endpoint cannot spin the CPU.
        let pause = backoff.min(end.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
    stats
}

async fn closed_worker(
    client: HttpClient,
    cfg: Arc<Config>,
    end: Instant,
    measure_start: Instant,
    index: usize,
    stats: SharedStats,
    step_slots: Arc<Vec<Mutex<StepStats>>>,
) {
    let plan = cfg.plan.clone();
    let mut rng = mixed_seed(0x9E37_79B9_7F4A_7C15, index);
    // Starting every worker at row 0 made all workers replay the same CSV row
    // in lockstep; stagger the starting row by worker index.
    let mut data_index = index;
    let mut vars = crate::capture::Vars::new();
    let mut ready_at = Instant::now();
    while Instant::now() < end {
        if let Some(ramp) = plan.as_ref().and_then(|plan| plan.ramp.as_ref()) {
            let elapsed = Instant::now().saturating_duration_since(measure_start);
            if index as u64 >= ramp.target_at(elapsed) {
                tokio::time::sleep(Duration::from_millis(20)).await;
                // Leaving the parked state: scheduler delay starts now, not
                // when the worker entered the park.
                ready_at = Instant::now();
                continue;
            }
        }
        let step_index = plan.as_ref().map(|plan| plan.pick(&mut rng));
        let step = match (&plan, step_index) {
            (Some(plan), Some(index)) => Some(&plan.steps[index]),
            _ => None,
        };
        let row = plan.as_ref().and_then(|plan| plan.row(data_index));
        let now = Instant::now();
        if now < ready_at {
            tokio::time::sleep(ready_at - now).await;
        }
        let request_started = Instant::now();
        let scheduler_delay = request_started.saturating_duration_since(ready_at);
        let outcome = do_request(&client, &cfg, step, row, &mut vars, end).await;
        record(
            &stats,
            outcome,
            scheduler_delay,
            step_index,
            &step_slots,
            request_started >= measure_start,
        );
        data_index += 1;
        let think = plan.as_ref().map(|plan| plan.think).unwrap_or_default();
        let pause = think.min(end.saturating_duration_since(Instant::now()));
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
        ready_at = Instant::now() + think;
    }
}

#[allow(clippy::too_many_arguments)]
async fn open_worker(
    client: HttpClient,
    cfg: Arc<Config>,
    rx: async_channel::Receiver<Instant>,
    stats: SharedStats,
    measure_start: Instant,
    end: Instant,
    index: usize,
    step_slots: Arc<Vec<Mutex<StepStats>>>,
) {
    let plan = cfg.plan.clone();
    let mut rng = mixed_seed(0x2545_F491_4F6C_DD1D, index);
    let mut data_index = index;
    let mut vars = crate::capture::Vars::new();
    while let Ok(scheduled) = rx.recv().await {
        let queue_delay = Instant::now().saturating_duration_since(scheduled);
        let step_index = plan.as_ref().map(|plan| plan.pick(&mut rng));
        let step = match (&plan, step_index) {
            (Some(plan), Some(index)) => Some(&plan.steps[index]),
            _ => None,
        };
        let row = plan.as_ref().and_then(|plan| plan.row(data_index));
        let outcome = do_request(&client, &cfg, step, row, &mut vars, end).await;
        record(
            &stats,
            outcome,
            queue_delay,
            step_index,
            &step_slots,
            scheduled >= measure_start,
        );
        data_index += 1;
    }
}

/// Draw the next gap in a Poisson process: the exponential distribution with
/// the given mean, capped at ten intervals so a rare draw cannot stall a
/// segment for long.
fn poisson_gap(mean: f64, state: &mut u64) -> Duration {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    let unit = ((x >> 11) as f64 + 1.0) / 9_007_199_254_740_992.0;
    let gap = (-unit.ln() * mean).min(mean * 10.0);
    Duration::from_secs_f64(gap)
}

async fn feed_open_loop(
    tx: async_channel::Sender<Instant>,
    cfg: Arc<Config>,
    started: Instant,
    measure_start: Instant,
    end: Instant,
    dropped: Arc<AtomicU64>,
    adaptive: Option<Arc<AtomicU64>>,
) {
    let base_rate = match cfg.mode {
        Mode::Open { rate, .. } => rate,
        Mode::Closed { .. } => return,
    };
    if let Some(rate) = adaptive {
        let mut state = mixed_seed(0x9E37_79B9_7F4A_7C15, 0x5EED);
        let mut at = started;
        loop {
            if at >= end {
                break;
            }
            let per_second = (rate.load(Ordering::Relaxed) as f64 / 1000.0).max(1.0);
            let mean = 1.0 / per_second;
            let gap = if cfg.poisson {
                poisson_gap(mean, &mut state)
            } else {
                Duration::from_secs_f64(mean)
            };
            at += gap;
            if at >= end {
                break;
            }
            let now = Instant::now();
            if now < at {
                sleep_until(at).await;
            }
            if tx.try_send(at).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        return;
    }
    let ramp = cfg.plan.as_ref().and_then(|plan| plan.ramp.clone());

    let mut segments: Vec<(Instant, Instant, u64)> = Vec::new();
    if measure_start > started {
        let warm_rate = ramp
            .as_ref()
            .and_then(|ramp| ramp.stages.first())
            .map(|stage| stage.target)
            .unwrap_or(base_rate);
        segments.push((started, measure_start, warm_rate));
    }
    match &ramp {
        Some(ramp) => {
            let mut cursor = measure_start;
            for stage in &ramp.stages {
                let next = cursor + stage.duration;
                segments.push((cursor, next, stage.target));
                cursor = next;
            }
        }
        None => segments.push((measure_start, end, base_rate)),
    }

    for (segment_start, segment_end, rate) in segments {
        if rate == 0 {
            continue;
        }
        if cfg.poisson {
            let mean = 1.0 / rate as f64;
            let mut state = mixed_seed(0x9E37_79B9_7F4A_7C15, 0x5EED);
            let mut at = segment_start;
            loop {
                at += poisson_gap(mean, &mut state);
                if at >= segment_end {
                    break;
                }
                let now = Instant::now();
                if now < at {
                    tokio::time::sleep(at - now).await;
                }
                if tx.try_send(at).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
            }
            continue;
        }
        let window = segment_end
            .saturating_duration_since(segment_start)
            .as_secs_f64();
        let total = (window * rate as f64).round() as u64;
        let mut issued = 0u64;
        while issued < total {
            let next_slot =
                segment_start + Duration::from_secs_f64((issued + 1) as f64 / rate as f64);
            let now = Instant::now();
            if now < next_slot {
                // Sleep until the next scheduled slot; the hybrid sleep/spin
                // keeps sub-millisecond spacing on coarse timers.
                sleep_until(next_slot).await;
            }
            let now = Instant::now();
            if now >= segment_end {
                break;
            }
            let elapsed = now.saturating_duration_since(segment_start).as_secs_f64();
            let due = ((elapsed * rate as f64).floor() as u64).min(total);
            if due <= issued {
                tokio::time::sleep(Duration::from_micros(50)).await;
                continue;
            }
            while issued < due {
                let scheduled =
                    segment_start + Duration::from_secs_f64((issued + 1) as f64 / rate as f64);
                if tx.try_send(scheduled).is_err() {
                    dropped.fetch_add(1, Ordering::Relaxed);
                }
                issued += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_headers_keeps_the_value_after_the_separator() {
        let headers = parse_headers(&["X-Test:  a b ".to_owned()]).unwrap();
        assert_eq!(headers, vec![("X-Test".to_owned(), " a b ".to_owned())]);
    }

    use super::{parse_headers, parse_proxy, poisson_gap, CookieJar, SET_COOKIE};
    use hyper::header::HeaderValue;
    use hyper::HeaderMap;

    #[test]
    fn poisson_gaps_average_the_target_rate() {
        let mut state = 0x1234_5678_9ABC_DEF0u64;
        let mean = 1.0 / 500.0;
        let draws = 20_000;
        let total: f64 = (0..draws)
            .map(|_| poisson_gap(mean, &mut state).as_secs_f64())
            .sum();
        let observed = total / draws as f64;
        assert!(
            (observed - mean).abs() / mean < 0.05,
            "observed mean {observed} is not within 5% of {mean}"
        );
        let capped = (0..10_000)
            .map(|_| poisson_gap(0.2, &mut state).as_secs_f64())
            .fold(0.0f64, f64::max);
        assert!(capped <= 2.0 + 1e-9, "gap {capped} exceeded ten intervals");
    }

    #[test]
    fn cookie_jar_round_trips_a_session_cookie() {
        let jar = CookieJar::default();
        let uri: hyper::Uri = "http://127.0.0.1:8080/app/login".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("session=abc; Path=/app; HttpOnly"),
        );
        jar.store(&headers, &uri);
        assert_eq!(jar.request_header(&uri).as_deref(), Some("session=abc"));

        let other: hyper::Uri = "http://127.0.0.1:8080/other".parse().unwrap();
        assert!(jar.request_header(&other).is_none());

        let mut expired = HeaderMap::new();
        expired.append(SET_COOKIE, HeaderValue::from_static("session=; Max-Age=0"));
        jar.store(&expired, &uri);
        assert!(jar.request_header(&uri).is_none());
    }

    #[test]
    fn secure_cookies_stay_off_cleartext() {
        let jar = CookieJar::default();
        let https: hyper::Uri = "https://example.test/".parse().unwrap();
        let http: hyper::Uri = "http://example.test/".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.append(SET_COOKIE, HeaderValue::from_static("token=abc; Secure"));
        jar.store(&headers, &https);
        assert!(jar.request_header(&http).is_none());
        assert_eq!(jar.request_header(&https).as_deref(), Some("token=abc"));
    }

    #[test]
    fn cookie_values_with_control_bytes_are_rejected() {
        assert!(super::valid_cookie_value("abc"));
        assert!(!super::valid_cookie_value("evil=\u{1b}[2J"));
        assert!(!super::valid_cookie_value("bell\u{7}"));
        assert!(!super::valid_cookie_value("a;b"));
        assert!(!super::valid_cookie_name("bad name"));
    }

    #[test]
    fn proxy_urls_are_parsed() {
        let proxy = parse_proxy("http://user:pass@127.0.0.1:8080").unwrap();
        assert_eq!(proxy.uri.to_string(), "http://127.0.0.1:8080/");
        assert_eq!(proxy.auth.as_deref(), Some("Basic dXNlcjpwYXNz"));
        assert!(parse_proxy("socks5://127.0.0.1:1080").is_err());
    }

    #[test]
    fn accepts_values_with_colons() {
        let headers = parse_headers(&["Authorization: Bearer a:b".to_owned()]).unwrap();
        assert_eq!(
            headers,
            vec![("Authorization".to_owned(), "Bearer a:b".to_owned())]
        );
    }

    #[test]
    fn rejects_malformed_headers() {
        assert!(parse_headers(&["no-colon".to_owned()]).is_err());
        assert!(parse_headers(&[": empty-name".to_owned()]).is_err());
    }
}
