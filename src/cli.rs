use std::time::Duration;

use clap::Parser;

#[derive(Debug, Parser)]
#[command(
    name = "ldost",
    version,
    about = "LDoST - authorized load analysis. Measures, never crashes."
)]
pub struct Cli {
    /// Target URL (http or https). Local addresses run directly; public hosts need confirmation.
    pub target: String,

    /// Closed-loop mode: number of concurrent connections.
    #[arg(short = 'c', long, default_value_t = 10)]
    pub concurrency: usize,

    /// Open-loop mode: target requests per second.
    #[arg(short = 'r', long)]
    pub rate: Option<u64>,

    /// Workers used to execute open-loop requests.
    #[arg(long, default_value_t = 64)]
    pub workers: usize,

    /// Test duration, e.g. 10s, 500ms, 1m.
    #[arg(short = 'd', long, default_value = "10s", value_parser = parse_duration)]
    pub duration: Duration,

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

    /// Write the final report as JSON to this path ("-" for stdout).
    #[arg(long, value_name = "PATH")]
    pub json: Option<String>,

    /// Lift the built-in rate/concurrency/duration ceilings (ownership confirmation still applies).
    #[arg(long)]
    pub unlimited: bool,

    /// Skip the interactive host confirmation. Only for authorized automation.
    #[arg(long)]
    pub assume_authorized: bool,
}

fn parse_duration(raw: &str) -> Result<Duration, String> {
    humantime::parse_duration(raw).map_err(|err| err.to_string())
}
