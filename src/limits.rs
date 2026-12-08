//! Single source of truth for every ceiling and period in the tool.
//!
//! Modules reference these values instead of declaring local constants so the
//! guards, readers and transports cannot drift apart. `docs/measurement-contract.md`
//! documents the user-facing limits that come from here.

use std::time::Duration;

/// Highest accepted `--rate` without `--unlimited`.
pub const MAX_RATE: u64 = 1_000;
/// Highest accepted `-c/--concurrency` without `--unlimited`.
pub const MAX_CONCURRENCY: usize = 50;
/// Highest accepted `--workers` without `--unlimited`.
pub const MAX_WORKERS: usize = 256;
/// Longest accepted `-d/--duration` without `--unlimited`.
pub const MAX_DURATION: Duration = Duration::from_secs(600);
/// Longest accepted `--timeout`.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(3600);
/// JSON report read back by `compare`.
pub const MAX_REPORT_BYTES: u64 = 32 * 1024 * 1024;
/// Baseline summary read by `--baseline`.
pub const MAX_BASELINE_BYTES: u64 = 8 * 1024 * 1024;

/// State files read back by the tool (config, profiles, archives).
pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
/// Scenario documents and data feeds.
pub const MAX_SCENARIO_BYTES: u64 = 16 * 1024 * 1024;
/// Data feed rows loaded into memory.
pub const MAX_FEED_ROWS: usize = 100_000;
/// Ramp stages accepted in a scenario.
pub const MAX_RAMP_STAGES: usize = 1_000;
/// Steps accepted in a scenario.
pub const MAX_STEPS: usize = 1_000;
/// Steps accepted from a HAR or OpenAPI document.
pub const MAX_IMPORT_STEPS: usize = 1_000;
/// Raw entries read from a document before deduplication.
pub const MAX_IMPORT_ENTRIES: usize = 10_000;
/// Imported documents on disk.
pub const MAX_IMPORT_BYTES: u64 = 32 * 1024 * 1024;

/// Held archives kept under the data directory.
pub const MAX_ARCHIVES: usize = 50;
/// `runs.log` size before it is rotated.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Report bodies captured for `expect` checks and captures.
pub const CHECK_BODY_LIMIT: usize = 1024 * 1024;
/// Response head bytes accepted by the raw transport.
pub const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Whole response bytes accepted by the raw transport.
pub const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// WebSocket message size accepted per frame burst.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// WebSocket single frame size.
pub const MAX_FRAME_BYTES: usize = 256 * 1024;
/// One line of the agent protocol or of an SSE stream.
pub const MAX_LINE_BYTES: u64 = 1024 * 1024;
/// Authentication line accepted by an agent (token only).
pub const MAX_AGENT_AUTH_BYTES: u64 = 4 * 1024;
/// One agent job line.
pub const MAX_AGENT_JOB_BYTES: u64 = 4 * 1024 * 1024;
/// One agent report line (histograms can be large).
pub const MAX_AGENT_REPORT_BYTES: u64 = 16 * 1024 * 1024;
/// Accepted agent connections.
pub const MAX_CONNECTIONS: usize = 16;
/// Concurrent jobs an agent runs.
pub const MAX_JOBS: usize = 4;
/// Agent handshake window.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// Pre-authentication window: a client must send its token within this.
pub const AGENT_AUTH_TIMEOUT: Duration = Duration::from_secs(5);
/// Accepted clock skew and replay-cache window for agent jobs.
pub const AGENT_REPLAY_WINDOW: u64 = 300;
/// Simultaneous Prometheus scrape connections.
pub const MAX_PROMETHEUS_CONNECTIONS: usize = 32;

/// Sampler and adaptive-controller tick.
pub const TICK_PERIOD: Duration = Duration::from_secs(1);
/// Alias kept for the adaptive controller's adjustment window.
pub const ADJUST_PERIOD: Duration = TICK_PERIOD;
/// Alias kept for scenario data feeds (same ceiling as scenario documents).
pub const MAX_FEED_BYTES: u64 = MAX_SCENARIO_BYTES;
