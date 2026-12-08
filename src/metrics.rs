use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use hdrhistogram::Histogram;
use serde::{Deserialize, Serialize};

const SIGFIG: u8 = 3;
// Steps share one accumulator each, but there can be a thousand of them, so
// step histograms trade precision for a compact footprint.
const STEP_SIGFIG: u8 = 2;

/// Largest sample the histograms keep: 24 hours in microseconds. Creating the
/// histograms with a fixed maximum keeps every worker at a few KiB instead of
/// letting auto-resize grow them to hundreds of KiB for a long timeout.
const MAX_SAMPLE_US: u64 = 3_600_000_000;

pub(crate) fn new_hist() -> Histogram<u64> {
    Histogram::new_with_max(MAX_SAMPLE_US, SIGFIG).expect("valid histogram configuration")
}

fn new_step_hist() -> Histogram<u64> {
    Histogram::new_with_max(MAX_SAMPLE_US, STEP_SIGFIG).expect("valid histogram configuration")
}

#[derive(Clone)]
pub struct WorkerStats {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    pub http_errors: u64,
    pub server_errors: u64,
    pub ok: u64,
    pub checks_failed: u64,
    pub capture_errors: u64,
    pub bytes: u64,
    pub latency_us: Histogram<u64>,
    pub ttfb_us: Histogram<u64>,
    pub corrected_us: Histogram<u64>,
    pub queue_us: Histogram<u64>,
    pub status: BTreeMap<u16, u64>,
}

impl Default for WorkerStats {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkerStats {
    pub fn new() -> Self {
        Self {
            attempted: 0,
            completed: 0,
            transport_errors: 0,
            http_errors: 0,
            server_errors: 0,
            ok: 0,
            checks_failed: 0,
            capture_errors: 0,
            bytes: 0,
            latency_us: new_hist(),
            ttfb_us: new_hist(),
            corrected_us: new_hist(),
            queue_us: new_hist(),
            status: BTreeMap::new(),
        }
    }

    pub fn record_success(
        &mut self,
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
        corrected: Duration,
        queue: Duration,
    ) {
        self.attempted += 1;
        self.completed += 1;
        self.bytes += bytes;
        if status >= 400 {
            self.http_errors += 1;
        }
        if status >= 500 {
            self.server_errors += 1;
        }
        if (200..400).contains(&status) {
            self.ok += 1;
        }
        *self.status.entry(status).or_insert(0) += 1;
        self.record_latency(latency, ttfb, corrected, queue);
    }

    pub fn record_failure(&mut self) {
        self.attempted += 1;
        self.transport_errors += 1;
    }

    /// The request completed, but the step's `expect` rules rejected the response.
    pub fn record_check_failure(
        &mut self,
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
        corrected: Duration,
        queue: Duration,
    ) {
        self.record_success(status, latency, ttfb, bytes, corrected, queue);
        self.checks_failed += 1;
    }

    /// A completed WebSocket round trip: the upgrade succeeded, so 101 counts
    /// as ok and no HTTP error is raised.
    pub fn record_ws_success(&mut self, latency: Duration, bytes: u64) {
        self.attempted += 1;
        self.completed += 1;
        self.ok += 1;
        self.bytes += bytes;
        *self.status.entry(101).or_insert(0) += 1;
        self.latency_us.record(to_micros(latency)).ok();
    }

    pub fn record_raw_success(&mut self, status: u16, latency: Duration, bytes: u64) {
        self.attempted += 1;
        self.completed += 1;
        self.bytes += bytes;
        if status >= 400 {
            self.http_errors += 1;
        }
        if status >= 500 {
            self.server_errors += 1;
        }
        if (200..400).contains(&status) {
            self.ok += 1;
        }
        *self.status.entry(status).or_insert(0) += 1;
        self.latency_us.record(to_micros(latency)).ok();
    }

    fn record_latency(
        &mut self,
        latency: Duration,
        ttfb: Duration,
        corrected: Duration,
        queue: Duration,
    ) {
        self.latency_us.record(to_micros(latency)).ok();
        self.ttfb_us.record(to_micros(ttfb)).ok();
        self.corrected_us.record(to_micros(corrected)).ok();
        self.queue_us.record(to_micros(queue)).ok();
    }

    pub fn merge(&mut self, other: WorkerStats) {
        self.merge_ref(&other);
    }

    /// Merges without copying the other side's histograms or status map.
    pub fn merge_ref(&mut self, other: &WorkerStats) {
        self.attempted = self.attempted.saturating_add(other.attempted);
        self.completed = self.completed.saturating_add(other.completed);
        self.transport_errors = self.transport_errors.saturating_add(other.transport_errors);
        self.http_errors = self.http_errors.saturating_add(other.http_errors);
        self.server_errors = self.server_errors.saturating_add(other.server_errors);
        self.ok = self.ok.saturating_add(other.ok);
        self.checks_failed = self.checks_failed.saturating_add(other.checks_failed);
        self.capture_errors = self.capture_errors.saturating_add(other.capture_errors);
        self.bytes = self.bytes.saturating_add(other.bytes);
        let _ = self.latency_us.add(&other.latency_us);
        let _ = self.ttfb_us.add(&other.ttfb_us);
        let _ = self.corrected_us.add(&other.corrected_us);
        let _ = self.queue_us.add(&other.queue_us);
        for (code, count) in &other.status {
            let slot = self.status.entry(*code).or_insert(0);
            *slot = slot.saturating_add(*count);
        }
    }
}

/// Per-step accumulator. A scenario step needs only latency and TTFB, so this
/// carries two histograms instead of the four in [`WorkerStats`], and one
/// instance is shared by every worker (instead of one per step per worker).
#[derive(Clone)]
pub struct StepStats {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    pub http_errors: u64,
    pub ok: u64,
    pub checks_failed: u64,
    pub capture_errors: u64,
    pub bytes: u64,
    pub latency_us: Histogram<u64>,
    pub ttfb_us: Histogram<u64>,
}

impl Default for StepStats {
    fn default() -> Self {
        Self::new()
    }
}

impl StepStats {
    pub fn new() -> Self {
        Self {
            attempted: 0,
            completed: 0,
            transport_errors: 0,
            http_errors: 0,
            ok: 0,
            checks_failed: 0,
            capture_errors: 0,
            bytes: 0,
            latency_us: new_step_hist(),
            ttfb_us: new_step_hist(),
        }
    }

    pub fn record_success(&mut self, status: u16, latency: Duration, ttfb: Duration, bytes: u64) {
        self.attempted += 1;
        self.completed += 1;
        self.bytes += bytes;
        if status >= 400 {
            self.http_errors += 1;
        }
        if (200..400).contains(&status) {
            self.ok += 1;
        }
        self.latency_us.record(to_micros(latency)).ok();
        self.ttfb_us.record(to_micros(ttfb)).ok();
    }

    pub fn record_check_failure(
        &mut self,
        status: u16,
        latency: Duration,
        ttfb: Duration,
        bytes: u64,
    ) {
        self.record_success(status, latency, ttfb, bytes);
        self.checks_failed += 1;
    }

    pub fn record_failure(&mut self) {
        self.attempted += 1;
        self.transport_errors += 1;
    }
}

#[derive(Clone)]
pub struct WindowStats {
    pub started: Instant,
    pub completed: u64,
    pub errors: u64,
    pub latency_us: Histogram<u64>,
    pub corrected_us: Histogram<u64>,
}

impl Default for WindowStats {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowStats {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            completed: 0,
            errors: 0,
            latency_us: new_hist(),
            corrected_us: new_hist(),
        }
    }

    pub fn record_success(&mut self, latency: Duration, corrected: Duration, _queue: Duration) {
        self.completed += 1;
        self.latency_us.record(to_micros(latency)).ok();
        self.corrected_us.record(to_micros(corrected)).ok();
    }

    pub fn record_failure(&mut self) {
        self.errors += 1;
    }

    pub fn merge(&mut self, other: &WindowStats) {
        self.completed = self.completed.saturating_add(other.completed);
        self.errors += other.errors;
        let _ = self.latency_us.add(&other.latency_us);
        let _ = self.corrected_us.add(&other.corrected_us);
    }

    pub fn reset(&mut self) {
        self.started = Instant::now();
        self.completed = 0;
        self.errors = 0;
        self.latency_us.reset();
        self.corrected_us.reset();
    }
}

fn to_micros(duration: Duration) -> u64 {
    (duration.as_micros().min(MAX_SAMPLE_US as u128)) as u64
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Percentiles {
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub p999: f64,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub stdev: f64,
}

impl Percentiles {
    pub fn from_hist_us(hist: &Histogram<u64>) -> Self {
        if hist.is_empty() {
            return Self::default();
        }
        let ms = |micros: u64| micros as f64 / 1_000.0;
        Self {
            p50: ms(hist.value_at_quantile(0.50)),
            p90: ms(hist.value_at_quantile(0.90)),
            p99: ms(hist.value_at_quantile(0.99)),
            p999: ms(hist.value_at_quantile(0.999)),
            min: ms(hist.min()),
            max: ms(hist.max()),
            mean: hist.mean() / 1_000.0,
            stdev: hist.stdev() / 1_000.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepSummary {
    pub name: String,
    pub attempted: u64,
    pub completed: u64,
    pub errors: u64,
    #[serde(default)]
    pub http_errors: u64,
    pub ok: u64,
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    pub bytes: u64,
    pub rps: f64,
    pub latency_ms: Percentiles,
    pub ttfb_ms: Percentiles,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sample {
    pub second: f64,
    pub completed: u64,
    pub rps: f64,
    pub errors: u64,
    pub p50_ms: f64,
    pub p99_ms: f64,
    pub corrected_p50_ms: f64,
    pub corrected_p99_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    pub http_errors: u64,
    pub server_errors: u64,
    pub ok: u64,
    pub bytes: u64,
    pub elapsed_s: f64,
    pub rps: f64,
    pub throughput_mib_s: f64,
    pub dropped: u64,
    pub latency_ms: Percentiles,
    pub ttfb_ms: Percentiles,
    pub corrected_ms: Percentiles,
    pub queue_ms: Percentiles,
    pub status_codes: BTreeMap<String, u64>,
    pub checks_failed: u64,
    #[serde(default)]
    pub capture_errors: u64,
    pub timeline: Vec<Sample>,
    pub steps: Vec<StepSummary>,
    /// Distributed only: agents that failed and are missing from the totals.
    #[serde(default)]
    pub agents_failed: u64,
}

impl Summary {
    pub fn empty() -> Self {
        summarize(WorkerStats::new(), Duration::ZERO, 0)
    }

    pub fn error_rate_percent(&self) -> f64 {
        if self.attempted == 0 {
            0.0
        } else {
            (self.transport_errors + self.http_errors) as f64 * 100.0 / self.attempted as f64
        }
    }

    pub fn check_failure_rate_percent(&self) -> f64 {
        if self.attempted == 0 {
            0.0
        } else {
            self.checks_failed as f64 * 100.0 / self.attempted as f64
        }
    }

    pub fn transport_error_rate_percent(&self) -> f64 {
        if self.attempted == 0 {
            0.0
        } else {
            self.transport_errors as f64 * 100.0 / self.attempted as f64
        }
    }

    pub fn http_error_rate_percent(&self) -> f64 {
        if self.attempted == 0 {
            0.0
        } else {
            self.http_errors as f64 * 100.0 / self.attempted as f64
        }
    }
}

pub fn summarize(stats: WorkerStats, elapsed: Duration, dropped: u64) -> Summary {
    let elapsed_s = elapsed.as_secs_f64().max(1e-9);
    let status_codes = stats
        .status
        .iter()
        .map(|(code, count)| (code.to_string(), *count))
        .collect();

    Summary {
        attempted: stats.attempted,
        completed: stats.completed,
        transport_errors: stats.transport_errors,
        http_errors: stats.http_errors,
        server_errors: stats.server_errors,
        ok: stats.ok,
        bytes: stats.bytes,
        elapsed_s,
        rps: stats.completed as f64 / elapsed_s,
        throughput_mib_s: stats.bytes as f64 / elapsed_s / 1_048_576.0,
        dropped,
        latency_ms: Percentiles::from_hist_us(&stats.latency_us),
        ttfb_ms: Percentiles::from_hist_us(&stats.ttfb_us),
        corrected_ms: Percentiles::from_hist_us(&stats.corrected_us),
        queue_ms: Percentiles::from_hist_us(&stats.queue_us),
        status_codes,
        checks_failed: stats.checks_failed,
        capture_errors: stats.capture_errors,
        timeline: Vec::new(),
        steps: Vec::new(),
        agents_failed: 0,
    }
}
