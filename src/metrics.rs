use std::collections::BTreeMap;
use std::time::Duration;

use hdrhistogram::Histogram;
use serde::Serialize;

const SIGFIG: u8 = 3;

pub struct WorkerStats {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    pub ok: u64,
    pub bytes: u64,
    pub latency_us: Histogram<u64>,
    pub ttfb_us: Histogram<u64>,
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
            ok: 0,
            bytes: 0,
            latency_us: Histogram::new(SIGFIG).expect("valid histogram configuration"),
            ttfb_us: Histogram::new(SIGFIG).expect("valid histogram configuration"),
            status: BTreeMap::new(),
        }
    }

    pub fn record_success(&mut self, status: u16, latency: Duration, ttfb: Duration, bytes: u64) {
        self.attempted += 1;
        self.completed += 1;
        self.bytes += bytes;
        if (200..400).contains(&status) {
            self.ok += 1;
        }
        *self.status.entry(status).or_insert(0) += 1;
        self.record_latency(latency, ttfb);
    }

    pub fn record_failure(&mut self) {
        self.attempted += 1;
        self.transport_errors += 1;
    }

    fn record_latency(&mut self, latency: Duration, ttfb: Duration) {
        self.latency_us.record(to_micros(latency)).ok();
        self.ttfb_us.record(to_micros(ttfb)).ok();
    }

    pub fn merge(&mut self, other: WorkerStats) {
        self.attempted += other.attempted;
        self.completed += other.completed;
        self.transport_errors += other.transport_errors;
        self.ok += other.ok;
        self.bytes += other.bytes;
        let _ = self.latency_us.add(&other.latency_us);
        let _ = self.ttfb_us.add(&other.ttfb_us);
        for (code, count) in other.status {
            *self.status.entry(code).or_insert(0) += count;
        }
    }
}

fn to_micros(duration: Duration) -> u64 {
    duration.as_micros().min(u64::MAX as u128) as u64
}

#[derive(Debug, Clone, Copy, Default, Serialize)]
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

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub attempted: u64,
    pub completed: u64,
    pub transport_errors: u64,
    pub ok: u64,
    pub bytes: u64,
    pub elapsed_s: f64,
    pub rps: f64,
    pub throughput_mib_s: f64,
    pub dropped: u64,
    pub latency_ms: Percentiles,
    pub ttfb_ms: Percentiles,
    pub status_codes: BTreeMap<String, u64>,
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
        ok: stats.ok,
        bytes: stats.bytes,
        elapsed_s,
        rps: stats.completed as f64 / elapsed_s,
        throughput_mib_s: stats.bytes as f64 / elapsed_s / 1_048_576.0,
        dropped,
        latency_ms: Percentiles::from_hist_us(&stats.latency_us),
        ttfb_ms: Percentiles::from_hist_us(&stats.ttfb_us),
        status_codes,
    }
}
