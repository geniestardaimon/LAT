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
}

#[derive(Debug, Clone)]
pub struct Check {
    pub metric: Metric,
    pub limit: f64,
    pub raw: String,
}

impl Check {
    pub fn actual(&self, summary: &Summary) -> f64 {
        match self.metric {
            Metric::P50 => summary.latency_ms.p50,
            Metric::P90 => summary.latency_ms.p90,
            Metric::P99 => summary.latency_ms.p99,
            Metric::P999 => summary.latency_ms.p999,
            Metric::ErrorRate => summary.error_rate_percent(),
            Metric::TransportErrorRate => summary.transport_error_rate_percent(),
            Metric::HttpErrorRate => summary.http_error_rate_percent(),
        }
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
        }
    }

    pub fn unit(&self) -> &'static str {
        match self.metric {
            Metric::ErrorRate | Metric::TransportErrorRate | Metric::HttpErrorRate => "%",
            _ => "ms",
        }
    }

    pub fn breached(&self, summary: &Summary) -> bool {
        let rate_metric = matches!(
            self.metric,
            Metric::ErrorRate | Metric::TransportErrorRate | Metric::HttpErrorRate
        );
        if !rate_metric && summary.completed == 0 {
            return true;
        }
        self.actual(summary) > self.limit
    }

    pub fn describe(&self, summary: &Summary) -> String {
        format!(
            "{} {:.2} {} exceeds the {:.2} {} limit",
            self.label(),
            self.actual(summary),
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
        other => {
            bail!("unknown metric '{other}' in --fail-on; use p50, p90, p99, p99.9, error-rate, transport-error-rate or http-error-rate")
        }
    };

    let value = value.trim();
    let rate_metric = matches!(
        metric,
        Metric::ErrorRate | Metric::TransportErrorRate | Metric::HttpErrorRate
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
}
