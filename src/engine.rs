use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Method, Request};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

use crate::cli::Cli;
use crate::guard::Target;
use crate::metrics::{summarize, Summary, WorkerStats};

pub type HttpClient = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

#[derive(Debug, Clone, Copy)]
pub enum Mode {
    Closed { concurrency: usize },
    Open { rate: u64, workers: usize },
}

#[derive(Debug, Clone)]
pub struct Config {
    pub uri: hyper::Uri,
    pub method: Method,
    pub headers: Vec<(String, String)>,
    pub body: Bytes,
    pub timeout: Duration,
    pub duration: Duration,
    pub mode: Mode,
}

impl Config {
    pub fn from_cli(cli: &Cli, target: &Target) -> Result<Self> {
        let uri: hyper::Uri = target
            .url
            .as_str()
            .parse()
            .context("target could not be converted to a request URI")?;
        let method = Method::from_bytes(cli.method.as_bytes())
            .with_context(|| format!("invalid HTTP method '{}'", cli.method))?;
        let headers = parse_headers(&cli.headers)?;
        let mode = match cli.rate {
            Some(rate) => Mode::Open {
                rate,
                workers: cli.workers,
            },
            None => Mode::Closed {
                concurrency: cli.concurrency,
            },
        };
        Ok(Self {
            uri,
            method,
            headers,
            body: Bytes::from(cli.body.clone().unwrap_or_default()),
            timeout: Duration::from_secs(cli.timeout.max(1)),
            duration: cli.duration,
            mode,
        })
    }

    pub fn mode_label(&self) -> String {
        match self.mode {
            Mode::Closed { concurrency } => format!("closed-loop, {concurrency} connections"),
            Mode::Open { rate, workers } => format!("open-loop, {rate} rps, {workers} workers"),
        }
    }
}

fn parse_headers(raw: &[String]) -> Result<Vec<(String, String)>> {
    let mut headers = Vec::with_capacity(raw.len());
    for header in raw {
        let (name, value) = header
            .split_once(':')
            .with_context(|| format!("invalid header '{header}', expected 'Name: value'"))?;
        let name = name.trim();
        if name.is_empty() {
            bail!("invalid header '{header}': empty name");
        }
        headers.push((name.to_owned(), value.trim().to_owned()));
    }
    Ok(headers)
}

pub fn build_client() -> Result<HttpClient> {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_nodelay(true);
    http.set_connect_timeout(Some(Duration::from_secs(10)));

    let tls = HttpsConnectorBuilder::new()
        .with_native_roots()
        .context("could not load the system TLS root store")?
        .https_or_http()
        .enable_http1()
        .wrap_connector(http);

    Ok(Client::builder(TokioExecutor::new())
        .pool_max_idle_per_host(256)
        .pool_idle_timeout(Duration::from_secs(30))
        .build(tls))
}

fn make_request(cfg: &Config) -> Request<Full<Bytes>> {
    let mut builder = Request::builder()
        .method(cfg.method.clone())
        .uri(cfg.uri.clone());
    for (name, value) in &cfg.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    builder
        .body(Full::new(cfg.body.clone()))
        .expect("request parts are validated before the run")
}

async fn do_request(client: &HttpClient, cfg: &Config, stats: &mut WorkerStats) {
    let started = Instant::now();
    let response = tokio::time::timeout(cfg.timeout, client.request(make_request(cfg))).await;

    let response = match response {
        Ok(Ok(response)) => response,
        _ => {
            stats.record_failure();
            return;
        }
    };

    let ttfb = started.elapsed();
    let status = response.status();

    match tokio::time::timeout(cfg.timeout, collect_body(response.into_body())).await {
        Ok(Ok(bytes)) => {
            stats.record_success(status.as_u16(), started.elapsed(), ttfb, bytes as u64)
        }
        _ => stats.record_failure(),
    }
}

async fn collect_body(body: Incoming) -> Result<usize, hyper::Error> {
    Ok(body.collect().await?.to_bytes().len())
}

pub async fn run(cfg: Arc<Config>, deadline: Instant) -> Result<Summary> {
    let client = build_client()?;
    let started = Instant::now();
    let mut dropped = 0u64;

    let handles: Vec<_> = match cfg.mode {
        Mode::Closed { concurrency } => (0..concurrency.max(1))
            .map(|_| tokio::spawn(closed_worker(client.clone(), cfg.clone(), deadline)))
            .collect(),
        Mode::Open { rate, workers } => {
            let (tx, rx) = async_channel::bounded::<()>(20_000);
            let worker_handles = (0..workers.max(1))
                .map(|_| tokio::spawn(open_worker(client.clone(), cfg.clone(), rx.clone())))
                .collect::<Vec<_>>();
            drop(rx);
            dropped = feed_open_loop(tx, rate, deadline).await;
            worker_handles
        }
    };

    let mut merged = WorkerStats::new();
    for handle in handles {
        let stats = handle.await.context("a worker task panicked")?;
        merged.merge(stats);
    }

    Ok(summarize(merged, started.elapsed(), dropped))
}

async fn closed_worker(client: HttpClient, cfg: Arc<Config>, deadline: Instant) -> WorkerStats {
    let mut stats = WorkerStats::new();
    while Instant::now() < deadline {
        do_request(&client, &cfg, &mut stats).await;
    }
    stats
}

async fn open_worker(
    client: HttpClient,
    cfg: Arc<Config>,
    rx: async_channel::Receiver<()>,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    while rx.recv().await.is_ok() {
        do_request(&client, &cfg, &mut stats).await;
    }
    stats
}

async fn feed_open_loop(tx: async_channel::Sender<()>, rate: u64, deadline: Instant) -> u64 {
    let start = Instant::now();
    let window = deadline.saturating_duration_since(start).as_secs_f64();
    let total_due = (window * rate as f64).floor() as u64;

    let mut issued = 0u64;
    let mut dropped = 0u64;
    let pause = Duration::from_millis(1);

    loop {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(start).as_secs_f64();
        let due = ((elapsed * rate as f64).floor() as u64).min(total_due);
        while issued < due {
            if tx.try_send(()).is_err() {
                dropped += 1;
            }
            issued += 1;
        }
        if issued >= total_due {
            break;
        }
        tokio::time::sleep(pause).await;
    }
    dropped
}
