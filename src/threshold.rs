use anyhow::{bail, Context, Result};

use crate::metrics::Summary;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    P50,
    P90,
    P99,
    P999,
    ErrorRate,
    TransportErrorRate,
    HttpErrorRate,
    CheckFailureRate,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub metric: Metric,
    pub limit: f64,
    pub raw: String,
}

/// Metric values a threshold can be evaluated against.
#[derive(Debug, Clone, Copy)]
pub struct Meters {
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub p999: f64,
    pub error_rate: f64,
    pub transport_error_rate: f64,
    pub http_error_rate: f64,
    pub check_failure_rate: f64,
}

impl Meters {
    pub fn from_summary(summary: &Summary) -> Self {
        Self {
            p50: summary.latency_ms.p50,
            p90: summary.latency_ms.p90,
            p99: summary.latency_ms.p99,
            p999: summary.latency_ms.p999,
            error_rate: summary.error_rate_percent(),
            transport_error_rate: summary.transport_error_rate_percent(),
            http_error_rate: summary.http_error_rate_percent(),
            check_failure_rate: summary.check_failure_rate_percent(),
        }
    }

    pub fn from_step(step: &crate::metrics::StepSummary) -> Self {
        let attempts = step.attempted.max(1) as f64;
        let transport_error_rate = step.errors as f64 * 100.0 / attempts;
        let http_error_rate = step.http_errors as f64 * 100.0 / attempts;
        let error_rate = (step.errors + step.http_errors) as f64 * 100.0 / attempts;
        Self {
            p50: step.latency_ms.p50,
            p90: step.latency_ms.p90,
            p99: step.latency_ms.p99,
            p999: step.latency_ms.p999,
            error_rate,
            transport_error_rate,
            http_error_rate,
            check_failure_rate: step.checks_failed as f64 * 100.0 / attempts,
        }
    }
}

impl Check {
    fn actual_meters(&self, meters: &Meters) -> f64 {
        match self.metric {
            Metric::P50 => meters.p50,
            Metric::P90 => meters.p90,
            Metric::P99 => meters.p99,
            Metric::P999 => meters.p999,
            Metric::ErrorRate => meters.error_rate,
            Metric::TransportErrorRate => meters.transport_error_rate,
            Metric::HttpErrorRate => meters.http_error_rate,
            Metric::CheckFailureRate => meters.check_failure_rate,
        }
    }

    pub fn actual(&self, summary: &Summary) -> f64 {
        self.actual_meters(&Meters::from_summary(summary))
    }

    pub fn label(&self) -> &'static str {
        match self.metric {
            Metric::P50 => "p50",
            Metric::P90 => "p90",
            Metric::P99 => "p99",
            Metric::P999 => "p99.9",
            Metric::ErrorRate => "error-rate",
            Metric::TransportErrorRate => "transport-error-rate",
            Metric::HttpErrorRate => "http-error-rate",
            Metric::CheckFailureRate => "check-failure-rate",
        }
    }

    pub fn unit(&self) -> &'static str {
        match self.metric {
            Metric::ErrorRate
            | Metric::TransportErrorRate
            | Metric::HttpErrorRate
            | Metric::CheckFailureRate => "%",
            _ => "ms",
        }
    }

    pub fn breached(&self, summary: &Summary) -> bool {
        self.breached_meters(
            &Meters::from_summary(summary),
            summary.attempted,
            summary.completed,
        )
    }

    pub fn breached_meters(&self, meters: &Meters, attempted: u64, completed: u64) -> bool {
        // A run that never sent a request cannot prove any gate; report it as
        // a breach instead of letting zero traffic satisfy a rate threshold.
        if attempted == 0 || completed == 0 {
            return true;
        }
        self.actual_meters(meters) > self.limit
    }

    pub fn describe(&self, summary: &Summary) -> String {
        self.describe_meters(&Meters::from_summary(summary), summary.attempted)
    }

    pub fn describe_meters(&self, meters: &Meters, attempted: u64) -> String {
        if attempted == 0 {
            return format!(
                "{} has no requests to evaluate against the {:.2} {} limit",
                self.label(),
                self.limit,
                self.unit()
            );
        }
        format!(
            "{} {:.2} {} exceeds the {:.2} {} limit",
            self.label(),
            self.actual_meters(meters),
            self.unit(),
            self.limit,
            self.unit()
        )
    }
}

pub fn parse(raw: &str) -> Result<Check> {
    let (key, value) = raw
        .split_once('=')
        .with_context(|| format!("invalid --fail-on '{raw}', expected METRIC=LIMIT"))?;
    let metric = match key.trim().to_ascii_lowercase().as_str() {
        "p50" => Metric::P50,
        "p90" => Metric::P90,
        "p99" => Metric::P99,
        "p999" | "p99.9" => Metric::P999,
        "error-rate" | "error_rate" | "errors" => Metric::ErrorRate,
        "transport-error-rate" | "transport_error_rate" => Metric::TransportErrorRate,
        "http-error-rate" | "http_error_rate" => Metric::HttpErrorRate,
        "check-failure-rate" | "check_failure_rate" | "checks" => Metric::CheckFailureRate,
        other => {
            bail!("unknown metric '{other}' in --fail-on; use p50, p90, p99, p99.9, error-rate, transport-error-rate, http-error-rate or check-failure-rate")
        }
    };

    let value = value.trim();
    let rate_metric = matches!(
        metric,
        Metric::ErrorRate
            | Metric::TransportErrorRate
            | Metric::HttpErrorRate
            | Metric::CheckFailureRate
    );
    let limit = if rate_metric {
        let percent = value
            .strip_suffix('%')
            .with_context(|| format!("error-rate limit '{value}' must be a percentage, e.g. 1%"))?;
        percent
            .trim()
            .parse::<f64>()
            .with_context(|| format!("invalid error-rate limit '{value}'"))?
    } else if value.chars().any(|ch| ch.is_alphabetic()) {
        crate::timefmt::parse(value)
            .map_err(|err| anyhow::anyhow!("invalid latency limit '{value}': {err}"))?
            .as_secs_f64()
            * 1_000.0
    } else {
        value
            .parse::<f64>()
            .with_context(|| format!("invalid latency limit '{value}' (use ms, e.g. 500ms)"))?
    };

    if !(limit.is_finite() && limit >= 0.0) {
        bail!("--fail-on limit must be a positive number, got '{value}'");
    }
    if rate_metric && limit > 100.0 {
        bail!("--fail-on percentage limits cannot exceed 100%, got '{value}'");
    }

    Ok(Check {
        metric,
        limit,
        raw: raw.to_owned(),
    })
}

pub fn parse_all(raw: &[String]) -> Result<Vec<Check>> {
    raw.iter().map(|item| parse(item)).collect()
}

pub fn evaluate(checks: &[Check], summary: &Summary) -> Vec<String> {
    checks
        .iter()
        .filter(|check| check.breached(summary))
        .map(|check| check.describe(summary))
        .collect()
}

/// Evaluate threshold expressions against a single scenario step.
pub fn evaluate_rules(
    rules: &[String],
    meters: &Meters,
    attempted: u64,
    completed: u64,
) -> Result<Vec<String>> {
    let mut breaches = Vec::new();
    for rule in rules {
        let check = parse(rule)?;
        if check.breached_meters(meters, attempted, completed) {
            breaches.push(check.describe_meters(meters, attempted));
        }
    }
    Ok(breaches)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary() -> Summary {
        let mut summary = Summary::empty();
        summary.attempted = 100;
        summary.completed = 100;
        summary.transport_errors = 2;
        summary.latency_ms.p50 = 10.0;
        summary.latency_ms.p99 = 200.0;
        summary
    }

    #[test]
    fn parses_latency_with_units() {
        let check = parse("p99=500ms").unwrap();
        assert_eq!(check.metric, Metric::P99);
        assert!((check.limit - 500.0).abs() < 1e-9);

        let check = parse("p50=1s").unwrap();
        assert!((check.limit - 1_000.0).abs() < 1e-9);
    }

    #[test]
    fn parses_error_rate_percent() {
        let check = parse("error-rate=1%").unwrap();
        assert_eq!(check.metric, Metric::ErrorRate);
        assert!((check.limit - 1.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_bad_check_syntax() {
        assert!(parse("p99").is_err());
        assert!(parse("p42=1ms").is_err());
        assert!(parse("error-rate=1").is_err());
        assert!(parse("p99=-5ms").is_err());
    }

    #[test]
    fn evaluates_breaches() {
        let summary = summary();
        assert!(evaluate(&[parse("p99=300ms").unwrap()], &summary).is_empty());
        let breaches = evaluate(
            &[parse("p99=100ms").unwrap(), parse("error-rate=1%").unwrap()],
            &summary,
        );
        assert_eq!(breaches.len(), 2);
        assert!(breaches.iter().any(|item| item.contains("error-rate")));
        assert!(breaches.iter().any(|item| item.contains("p99")));
    }

    #[test]
    fn counts_http_errors_and_requires_samples() {
        let mut summary = Summary::empty();
        summary.attempted = 10;
        summary.completed = 10;
        summary.http_errors = 10;
        let breaches = evaluate(
            &[
                parse("http-error-rate=1%").unwrap(),
                parse("error-rate=1%").unwrap(),
            ],
            &summary,
        );
        assert_eq!(breaches.len(), 2);

        let empty = Summary::empty();
        assert!(parse("p99=1ms").unwrap().breached(&empty));
    }

    #[test]
    fn zero_traffic_cannot_satisfy_a_rate_gate() {
        let empty = Summary::empty();
        assert!(parse("error-rate=1%").unwrap().breached(&empty));
        assert!(parse("p99=1ms").unwrap().breached(&empty));
    }

    #[test]
    fn rejects_percentage_limits_above_100() {
        assert!(parse("error-rate=101%").is_err());
        assert!(parse("p99=101%").is_err());
    }

    #[test]
    fn evaluates_rules_against_a_step() {
        let step = crate::metrics::StepSummary {
            name: "home".to_owned(),
            attempted: 10,
            completed: 10,
            errors: 1,
            http_errors: 2,
            ok: 9,
            checks_failed: 2,
            capture_errors: 0,
            bytes: 0,
            rps: 1.0,
            latency_ms: crate::metrics::Percentiles {
                p99: 200.0,
                ..crate::metrics::Percentiles::default()
            },
            ttfb_ms: crate::metrics::Percentiles::default(),
        };
        let meters = Meters::from_step(&step);
        let breaches = evaluate_rules(
            &[
                "p99=100ms".to_owned(),
                "check-failure-rate=10%".to_owned(),
                "error-rate=20%".to_owned(),
                "http-error-rate=15%".to_owned(),
                "transport-error-rate=15%".to_owned(),
            ],
            &meters,
            step.attempted,
            step.completed,
        )
        .unwrap();
        assert_eq!(breaches.len(), 4);
        assert!(breaches.iter().any(|item| item.contains("p99")));
        assert!(breaches
            .iter()
            .any(|item| item.contains("check-failure-rate")));
        assert!(breaches
            .iter()
            .any(|item| item.contains("error-rate") && !item.contains("http-")));
        assert!(breaches.iter().any(|item| item.contains("http-error-rate")));
        assert!(!breaches
            .iter()
            .any(|item| item.contains("transport-error-rate")));
    }
}
