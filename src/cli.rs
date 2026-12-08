use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};

/// Request transport used for HTTP targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Transport {
    /// hyper client: HTTP/2, TLS, proxies, cookies, scenarios.
    Hyper,
    /// Hand-written HTTP/1.1 keep-alive: counters and latency only.
    Raw,
    /// Hand-written HTTP/1.1 keep-alive with full analytics.
    Fast,
}

impl Transport {
    /// True for the transports that use the hand-written client.
    pub fn is_handwritten(self) -> bool {
        matches!(self, Self::Raw | Self::Fast)
    }
}

#[derive(Parser)]
#[command(
    name = "lat",
    version = crate::VERSION,
    long_version = crate::LONG_VERSION,
    about = "LAT - authorized load analysis. Measures, never crashes."
)]
pub struct Cli {
    /// Target URL (http or https); omit it (or pass "tui") to open the interactive setup.
    /// Local addresses run directly; public hosts need confirmation.
    pub target: Option<String>,

    /// Run a companion command instead of a load test.
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Closed-loop mode: number of concurrent connections.
    #[arg(short = 'c', long, default_value_t = 10)]
    pub concurrency: usize,

    /// Open-loop mode: target requests per second. When set, it takes
    /// precedence over -c/--concurrency.
    #[arg(short = 'r', long)]
    pub rate: Option<u64>,

    /// Workers used to execute open-loop requests.
    #[arg(long, default_value_t = 64)]
    pub workers: usize,

    /// Draw open-loop arrivals from a Poisson process (exponential gaps around
    /// the target rate) instead of a fixed cadence. Requires -r/--rate.
    #[arg(long)]
    pub poisson: bool,

    /// Request transport: `hyper` (default, full features), `raw` (counters and
    /// latency only) or `fast` (raw loop with full analytics). Raw and fast
    /// reject rate, scenario, proxy, cookies, TLS and HTTP/2.
    #[arg(long, value_enum, default_value_t = Transport::Hyper)]
    pub transport: Transport,

    /// Adaptive mode: steer the offered rate towards METRIC=LIMIT, for
    /// example `--slo p99=50ms`. Requires -r/--rate as the starting point.
    #[arg(long)]
    pub slo: Option<String>,

    /// Lower bound for the adaptive rate (requests per second).
    #[arg(long)]
    pub rate_min: Option<f64>,

    /// Upper bound for the adaptive rate (requests per second).
    #[arg(long)]
    pub rate_max: Option<f64>,

    /// Talk to the target over WebSocket: one connection per worker, and every
    /// message send is measured as a round trip. Use a ws:// or wss:// target.
    #[arg(long)]
    pub ws: bool,

    /// Message sent by each WebSocket round trip.
    #[arg(long, default_value = "ping")]
    pub ws_message: String,

    /// Consume a Server-Sent Events stream and measure event inter-arrival
    /// latency instead of request latency. Use an http:// or https:// target.
    #[arg(long)]
    pub sse: bool,

    /// Spread the closed-loop run across remote agents: a comma-separated list
    /// of host:port addresses. Requires --agent-token and --agent-fingerprint.
    #[arg(long, value_name = "ADDR,...")]
    pub agents: Option<String>,

    /// Agent TLS certificate fingerprints (sha256 hex), one per agent or a
    /// single value shared by all. The agent prints its fingerprint at startup.
    #[arg(long, value_name = "HEX,...")]
    pub agent_fingerprint: Option<String>,

    /// Agent token(s): one shared token or one per agent, comma-separated (or
    /// set LAT_AGENT_TOKEN for a single agent).
    #[arg(long, value_name = "TOKEN,...")]
    pub agent_token: Option<String>,

    /// Test duration, e.g. 10s, 500ms, 1m.
    #[arg(short = 'd', long, default_value = "10s", value_parser = parse_duration)]
    pub duration: Duration,

    /// Declarative scenario JSON: weighted steps, ramp stages, think time, CSV data.
    #[arg(long, value_name = "PATH")]
    pub scenario: Option<PathBuf>,

    /// JSON config file with defaults; explicit CLI flags win.
    #[arg(long, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// HTTP method.
    #[arg(short = 'm', long, default_value = "GET")]
    pub method: String,

    /// Extra header, repeatable: -H "Accept: */*".
    #[arg(short = 'H', long = "header", value_name = "NAME: VALUE")]
    pub headers: Vec<String>,

    /// Request body.
    #[arg(short = 'b', long)]
    pub body: Option<String>,

    /// Per-request timeout in seconds.
    #[arg(long, default_value_t = 10)]
    pub timeout: u64,

    /// Force HTTP/2 (prior knowledge on http://, ALPN on https://).
    /// Without it, HTTPS negotiates h2 or http/1.1 through ALPN.
    #[arg(long)]
    pub http2: bool,

    #[arg(long, conflicts_with = "http2")]
    pub no_http2: bool,

    #[arg(long, conflicts_with = "cookie_jar")]
    pub no_cookie_jar: bool,

    /// Route traffic through an HTTP CONNECT proxy, e.g. http://user:pass@127.0.0.1:8080.
    #[arg(long, value_name = "URL")]
    pub proxy: Option<String>,

    /// Disable TLS certificate verification. Only for controlled test targets.
    #[arg(long)]
    pub insecure: bool,

    /// Extra PEM root certificate(s) to trust.
    #[arg(long, value_name = "PATH")]
    pub ca_cert: Option<PathBuf>,

    /// PEM client certificate for mutual TLS.
    #[arg(long, value_name = "PATH", requires = "client_key")]
    pub client_cert: Option<PathBuf>,

    /// PEM private key for mutual TLS.
    #[arg(long, value_name = "PATH", requires = "client_cert")]
    pub client_key: Option<PathBuf>,

    /// Keep cookies set by the target for the rest of the run.
    #[arg(long)]
    pub cookie_jar: bool,

    /// Send an Authorization header with a bearer token.
    #[arg(long, value_name = "TOKEN", conflicts_with = "basic")]
    pub bearer: Option<String>,

    /// Send an Authorization: Basic header derived from USER:PASS.
    #[arg(long, value_name = "USER:PASS", conflicts_with = "bearer")]
    pub basic: Option<String>,

    /// Write the final report as JSON to this path ("-" for stdout).
    #[arg(long, value_name = "PATH")]
    pub json: Option<String>,

    /// Write a JUnit XML report (CI test results) to this path.
    #[arg(long, value_name = "PATH")]
    pub junit: Option<String>,

    /// Write the one-second timeline as CSV to this path.
    #[arg(long, value_name = "PATH")]
    pub csv: Option<String>,

    /// Stream one JSON event per line to this file.
    #[arg(long, value_name = "PATH")]
    pub ndjson: Option<String>,

    /// Write a self-contained HTML report to this path.
    #[arg(long, value_name = "PATH")]
    pub html: Option<String>,

    /// Compare this run against a previous JSON report.
    #[arg(long, value_name = "PATH")]
    pub baseline: Option<String>,

    /// Serve live Prometheus metrics on ADDR (loopback only); requires --prometheus-token.
    #[arg(long, value_name = "ADDR")]
    pub prometheus: Option<std::net::SocketAddr>,

    /// Print shell completions to stdout and exit.
    #[arg(long, value_name = "SHELL")]
    pub completions: Option<clap_complete::Shell>,

    /// Print a man page to stdout and exit.
    #[arg(long)]
    pub man: bool,

    /// Split the run across this many local processes and merge exact percentiles.
    #[arg(long, default_value_t = 1, value_name = "N")]
    pub shards: usize,

    /// Internal: index of this shard process.
    #[arg(long, hide = true)]
    pub shard_index: Option<usize>,

    /// Internal: total number of shard processes.
    #[arg(long, hide = true)]
    pub shard_total: Option<usize>,

    /// Internal: where this shard writes its histogram report.
    #[arg(long, hide = true, value_name = "PATH")]
    pub shard_out: Option<PathBuf>,

    /// Lift the built-in rate/concurrency/duration ceilings; requires --acknowledge-risk.
    #[arg(long)]
    pub unlimited: bool,

    /// Skip the interactive host confirmation; requires --acknowledge-risk.
    #[arg(long)]
    pub assume_authorized: bool,

    /// Acknowledge the safety property removed by --unlimited, --assume-authorized or --proxy.
    #[arg(long)]
    pub acknowledge_risk: bool,

    /// Bearer token for the Prometheus endpoint; required with --prometheus.
    #[arg(long, value_name = "TOKEN")]
    pub prometheus_token: Option<String>,

    /// Disable the live dashboard and print only the final report.
    #[arg(long)]
    pub no_tui: bool,

    /// Fail with exit code 2 when a metric breaches the limit, e.g. --fail-on p99=500ms
    /// or --fail-on error-rate=1%. Repeatable.
    #[arg(long = "fail-on", value_name = "METRIC=LIMIT")]
    pub fail_on: Vec<String>,
}

fn parse_duration(raw: &str) -> Result<Duration, String> {
    crate::timefmt::parse(raw)
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Write a starter config file and exit.
    Init {
        /// Destination for the starter config.
        #[arg(default_value = "lat.json")]
        path: PathBuf,
    },
    /// Compare two JSON reports and flag regressions.
    Compare {
        /// Baseline report (the older run).
        base: PathBuf,
        /// Current report (the newer run).
        current: PathBuf,
        /// Allowed regression per metric, in percent.
        #[arg(long, default_value_t = 5.0)]
        tolerance: f64,
    },
    /// Convert a recorded document into a LAT scenario.
    #[command(subcommand)]
    Import(ImportSource),
    /// Serve distributed jobs for a master running `lat --agents`.
    Agent {
        /// Address to bind the agent to.
        #[arg(long, default_value = "127.0.0.1:7878")]
        bind: std::net::SocketAddr,
        /// Shared token; required for every bind (or LAT_AGENT_TOKEN).
        #[arg(long)]
        token: Option<String>,
        /// TLS certificate PEM for the agent. Defaults to a generated
        /// certificate kept under the LAT data directory.
        #[arg(long, value_name = "PATH")]
        tls_cert: Option<std::path::PathBuf>,
        /// TLS private key PEM for the agent.
        #[arg(long, value_name = "PATH")]
        tls_key: Option<std::path::PathBuf>,
        /// Allow jobs that target public addresses (refused by default).
        #[arg(long)]
        allow_public: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum ImportSource {
    /// Import a HAR export.
    Har {
        /// HAR file to read.
        file: PathBuf,
        /// Write the scenario here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Turn recorded response statuses into expect blocks.
        #[arg(long)]
        with_checks: bool,
        /// Keep credential-bearing headers (Authorization, Cookie, API keys).
        #[arg(long)]
        keep_headers: bool,
        /// Keep recorded request bodies (they may contain passwords or tokens).
        #[arg(long)]
        keep_body: bool,
    },
    /// Import an OpenAPI 3 document.
    Openapi {
        /// OpenAPI file to read.
        file: PathBuf,
        /// Write the scenario here instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Keep example request bodies (they may contain passwords or tokens).
        #[arg(long)]
        keep_body: bool,
    },
}
