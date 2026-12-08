use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Result};
use hdrhistogram::Histogram;

use crate::engine::SharedStats;
use crate::metrics::new_hist;
use crate::threshold::{Check, Metric};

use crate::limits::ADJUST_PERIOD;

/// An SLO that the adaptive controller steers towards.
#[derive(Debug, Clone)]
pub struct Slo {
    pub check: Check,
    pub min: f64,
    pub max: f64,
}

pub fn parse(spec: &str, min: Option<f64>, max: Option<f64>) -> Result<Slo> {
    let check = crate::threshold::parse(spec)?;
    if !matches!(
        check.metric,
        Metric::P50 | Metric::P90 | Metric::P99 | Metric::P999 | Metric::ErrorRate
    ) {
        bail!(
            "adaptive mode can steer p50, p90, p99, p99.9 or error-rate, not '{}'",
            check.raw
        );
    }
    let min = min.unwrap_or(10.0);
    let max = max.unwrap_or(1_000_000.0);
    if !min.is_finite() || !max.is_finite() || min <= 0.0 || max <= min {
        bail!("adaptive bounds must satisfy 0 < --rate-min < --rate-max (got {min} and {max})");
    }
    Ok(Slo { check, min, max })
}

/// The controller aims at 85% of the limit so the run sits below the SLO.
pub fn target(slo: &Slo) -> f64 {
    slo.check.limit * 0.85
}

/// Cumulative totals this controller observes between adjustments.
pub struct Meter {
    latency: Histogram<u64>,
    corrected: Histogram<u64>,
    completed: u64,
    transport: u64,
    errors: u64,
}

impl Meter {
    fn empty() -> Self {
        Self {
            latency: new_hist(),
            corrected: new_hist(),
            completed: 0,
            transport: 0,
            errors: 0,
        }
    }

    fn from_workers(workers: &[SharedStats]) -> Self {
        let mut meter = Self::empty();
        for worker in workers {
            let state = worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            meter.completed += state.stats.completed;
            meter.transport += state.stats.transport_errors;
            meter.errors += state.stats.transport_errors + state.stats.http_errors;
            let _ = meter.latency.add(&state.stats.latency_us);
            let _ = meter.corrected.add(&state.stats.corrected_us);
        }
        meter
    }

    /// The activity since `previous` was taken.
    fn delta(&self, previous: &Self) -> Self {
        let mut latency = self.latency.clone();
        if latency.subtract(&previous.latency).is_err() {
            latency = self.latency.clone();
        }
        let mut corrected = self.corrected.clone();
        if corrected.subtract(&previous.corrected).is_err() {
            corrected = self.corrected.clone();
        }
        Self {
            latency,
            corrected,
            completed: self.completed.saturating_sub(previous.completed),
            transport: self.transport.saturating_sub(previous.transport),
            errors: self.errors.saturating_sub(previous.errors),
        }
    }
}

/// Measures the SLO metric over the observed interval; `None` when empty.
pub fn value(check: &Check, meter: &Meter) -> Option<f64> {
    // Attempted = completed + transport failures, matching the summary counters.
    let total = meter.completed + meter.transport;
    if total == 0 {
        return None;
    }
    // The corrected histogram includes scheduler queueing, so it reflects the
    // latency a client would see; fall back to raw latency when it is empty.
    let source = if meter.corrected.is_empty() {
        &meter.latency
    } else {
        &meter.corrected
    };
    let quantile = |q: f64| Some(source.value_at_quantile(q) as f64 / 1000.0);
    match check.metric {
        Metric::P50 => quantile(0.5),
        Metric::P90 => quantile(0.9),
        Metric::P99 => quantile(0.99),
        Metric::P999 => quantile(0.999),
        Metric::ErrorRate => Some(meter.errors as f64 / total as f64 * 100.0),
        _ => None,
    }
}

/// Additive increase, multiplicative decrease on the offered rate, with a
/// small deadband so p99 noise around the target does not make the rate hunt.
pub fn adjust(slo: &Slo, current: f64, measured: f64) -> f64 {
    const DEADBAND: f64 = 0.02;
    if measured > slo.check.limit {
        // A configured floor above the current rate must not turn a decrease
        // into an increase while the SLO is already violated.
        (current * 0.85).max(slo.min).min(current)
    } else if measured <= target(slo) * (1.0 - DEADBAND) {
        (current * 1.10).min(slo.max)
    } else {
        current
    }
}

pub async fn control(
    slo: Slo,
    rate: Arc<AtomicU64>,
    workers: Vec<SharedStats>,
    measure_start: Instant,
    end: Instant,
    dropped: Arc<AtomicU64>,
) {
    let mut current = rate.load(Ordering::Relaxed) as f64 / 1000.0;
    let mut peak = current;
    let mut previous = Meter::empty();
    let mut last_dropped = dropped.load(Ordering::Relaxed);
    let mut ticker = tokio::time::interval(ADJUST_PERIOD);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut cooldown_until = Instant::now();
    loop {
        ticker.tick().await;
        let now = Instant::now();
        if now >= end {
            break;
        }
        if now < measure_start {
            previous = Meter::from_workers(&workers);
            last_dropped = dropped.load(Ordering::Relaxed);
            continue;
        }
        // Adjust at most every other tick: one window of observation after
        // each change prevents the controller from chasing its own effect.
        if now < cooldown_until {
            continue;
        }
        let cumulative = Meter::from_workers(&workers);
        let window = cumulative.delta(&previous);
        previous = cumulative;
        let now_dropped = dropped.load(Ordering::Relaxed);
        let starving = now_dropped > last_dropped;
        last_dropped = now_dropped;
        if starving {
            // Arrivals are being dropped, so the target cannot keep up: back off
            // even when the measured metric looks healthy.
            current = (current * 0.85).max(slo.min);
            rate.store((current * 1000.0).round() as u64, Ordering::Relaxed);
            cooldown_until = now + ADJUST_PERIOD;
            continue;
        }
        let Some(measured) = value(&slo.check, &window) else {
            continue;
        };
        let next = adjust(&slo, current, measured);
        if next > current {
            peak = peak.max(next);
        }
        current = next;
        rate.store((current * 1000.0).round() as u64, Ordering::Relaxed);
        cooldown_until = now + ADJUST_PERIOD;
    }
    if !crate::engine::quiet() {
        eprintln!("lat: adaptive rate settled at {current:.0} req/s (peak {peak:.0})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn slo(spec: &str) -> Slo {
        parse(spec, None, None).unwrap()
    }

    fn meter(completed: u64, errors: u64, latency: Duration) -> Meter {
        let mut meter = Meter::empty();
        meter.completed = completed;
        meter.transport = errors;
        meter.errors = errors;
        for _ in 0..completed {
            meter.latency.record(latency.as_micros() as u64).unwrap();
        }
        meter
    }

    #[test]
    fn parses_supported_slos() {
        assert_eq!(slo("p99=50ms").check.limit, 50.0);
        assert_eq!(slo("error-rate=1%").check.limit, 1.0);
        assert!(parse("p99=50ms", Some(0.0), None).is_err());
        assert!(parse("p99=50ms", Some(100.0), Some(50.0)).is_err());
        assert!(parse("transport-error-rate=1%", None, None).is_err());
    }

    #[test]
    fn adjusts_between_bounds() {
        let slo = parse("p99=50ms", Some(100.0), Some(1000.0)).unwrap();
        assert_eq!(adjust(&slo, 500.0, 10.0), 550.0);
        assert_eq!(adjust(&slo, 500.0, 60.0), 425.0);
        assert_eq!(adjust(&slo, 500.0, 45.0), 500.0);
        assert_eq!(adjust(&slo, 100.0, 60.0), 100.0);
        assert_eq!(adjust(&slo, 950.0, 1.0), 1000.0);
        let mut floored = slo.clone();
        floored.min = 600.0;
        assert_eq!(adjust(&floored, 500.0, 60.0), 500.0);
    }

    #[test]
    fn measures_latency_and_error_rate() {
        let check = slo("p99=50ms").check;
        assert!(value(&check, &meter(0, 0, Duration::ZERO)).is_none());
        let sample = meter(9, 1, Duration::from_millis(10));
        let p99 = value(&check, &sample).unwrap();
        assert!((p99 - 10.0).abs() < 1.0, "p99 was {p99}");
        let errors = value(&slo("error-rate=1%").check, &sample).unwrap();
        assert!((errors - 10.0).abs() < 0.01, "error rate was {errors}");
    }

    #[test]
    fn takes_the_interval_delta() {
        let previous = meter(100, 0, Duration::from_millis(10));
        let mut current = previous.delta(&Meter::empty());
        current.completed = 200;
        current.errors = 0;
        for _ in 0..100 {
            current.latency.record(20_000).unwrap();
        }
        let delta = current.delta(&previous);
        assert_eq!(delta.completed, 100);
        let p99 = value(&slo("p99=50ms").check, &delta).unwrap();
        assert!((p99 - 20.0).abs() < 2.0, "p99 was {p99}");
    }
}
