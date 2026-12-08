use std::convert::Infallible;
use std::sync::Arc;

use anyhow::Result;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::header::AUTHORIZATION;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use crate::engine::LiveSink;
use crate::metrics::Summary;

pub async fn serve(
    listener: TcpListener,
    sink: Arc<LiveSink>,
    token: Option<String>,
) -> Result<()> {
    let limit = Arc::new(Semaphore::new(crate::limits::MAX_PROMETHEUS_CONNECTIONS));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            // Over the connection budget: drop the socket instead of spawning
            // an unbounded number of tasks.
            continue;
        };
        let sink = sink.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let io = TokioIo::new(stream);
            let service = service_fn(move |request| {
                let sink = sink.clone();
                let token = token.clone();
                async move { Ok::<_, Infallible>(respond(&sink, request, token.as_deref())) }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });
    }
}

fn respond(
    sink: &LiveSink,
    request: Request<Incoming>,
    token: Option<&str>,
) -> Response<Full<Bytes>> {
    if request.uri().path() != "/metrics" {
        return text(StatusCode::NOT_FOUND, "not found\n");
    }
    if token.is_some() {
        let header = request
            .headers()
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        if !token_matches(header, token) {
            return text(StatusCode::UNAUTHORIZED, "unauthorized\n");
        }
    }
    match sink.latest() {
        Some(summary) => text(StatusCode::OK, &render(&summary)),
        None => text(StatusCode::OK, "# LAT has not sampled a measurement yet\n"),
    }
}

fn token_matches(header: Option<&str>, expected: Option<&str>) -> bool {
    match expected {
        None => true,
        Some(token) => match header.and_then(|value| value.split_once(' ')) {
            Some((scheme, value)) if scheme.eq_ignore_ascii_case("bearer") => {
                constant_time_eq(value.as_bytes(), token.as_bytes())
            }
            _ => false,
        },
    }
}

/// Compare two byte strings without early exit or a length-dependent loop.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    use sha2::{Digest as _, Sha256};
    let a = Sha256::digest(left);
    let b = Sha256::digest(right);
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn text(status: StatusCode, body: &str) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header("content-type", "text/plain; version=0.0.4; charset=utf-8")
        .header("cache-control", "no-store")
        .body(Full::new(Bytes::from(body.to_owned())))
        .expect("valid metrics response")
}

pub fn render(summary: &Summary) -> String {
    fn gauge(out: &mut String, name: &str, help: &str, value: f64) {
        out.push_str(&format!(
            "# HELP {name} {help}\n# TYPE {name} gauge\n{name} {value:.6}\n"
        ));
    }

    let mut out = String::with_capacity(1024);
    out.push_str(&format!(
        "# HELP lat_info Build information.\n# TYPE lat_info gauge\nlat_info{{version=\"{}\"}} 1\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "# HELP lat_requests_total Requests completed.\n# TYPE lat_requests_total counter\nlat_requests_total {}\n",
        summary.completed
    ));
    out.push_str(&format!(
        "# HELP lat_errors_total Transport errors and timeouts.\n# TYPE lat_errors_total counter\nlat_errors_total {}\n",
        summary.transport_errors
    ));
    out.push_str(&format!(
        "# HELP lat_http_errors_total HTTP responses with status >= 400.\n# TYPE lat_http_errors_total counter\nlat_http_errors_total {}\n",
        summary.http_errors
    ));
    out.push_str(&format!(
        "# HELP lat_server_errors_total HTTP responses with status >= 500.\n# TYPE lat_server_errors_total counter\nlat_server_errors_total {}\n",
        summary.server_errors
    ));
    out.push_str(&format!(
        "# HELP lat_dropped_total Scheduled requests dropped because the queue was full.\n# TYPE lat_dropped_total counter\nlat_dropped_total {}\n",
        summary.dropped
    ));
    out.push_str(&format!(
        "# HELP lat_bytes_total Response bytes received.\n# TYPE lat_bytes_total counter\nlat_bytes_total {}\n",
        summary.bytes
    ));
    // The dashboard plots this as an instantaneous rate; use the latest
    // sampler window rather than the run-average when a timeline exists.
    let current_rps = summary
        .timeline
        .last()
        .map(|sample| sample.rps)
        .unwrap_or(summary.rps);
    gauge(
        &mut out,
        "lat_rps",
        "Requests per second over the last sampler window.",
        current_rps,
    );
    gauge(
        &mut out,
        "lat_error_rate_percent",
        "Transport and HTTP error rate in percent.",
        summary.error_rate_percent(),
    );
    gauge(
        &mut out,
        "lat_latency_p50_ms",
        "Median request latency in milliseconds.",
        summary.latency_ms.p50,
    );
    gauge(
        &mut out,
        "lat_latency_p90_ms",
        "90th percentile request latency in milliseconds.",
        summary.latency_ms.p90,
    );
    gauge(
        &mut out,
        "lat_latency_p99_ms",
        "99th percentile request latency in milliseconds.",
        summary.latency_ms.p99,
    );
    gauge(
        &mut out,
        "lat_latency_p999_ms",
        "99.9th percentile request latency in milliseconds.",
        summary.latency_ms.p999,
    );
    gauge(
        &mut out,
        "lat_corrected_p99_ms",
        "99th percentile latency corrected for open-loop queueing in milliseconds.",
        summary.corrected_ms.p99,
    );
    out.push_str(
        "# HELP lat_status_total HTTP responses by status code.\n# TYPE lat_status_total counter\n",
    );
    for (code, count) in &summary.status_codes {
        out.push_str(&format!("lat_status_total{{code=\"{code}\"}} {count}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_counters_and_gauges() {
        let mut summary = Summary::empty();
        summary.completed = 10;
        summary.transport_errors = 1;
        summary.rps = 5.0;
        summary.status_codes.insert("200".to_owned(), 10);
        let text = render(&summary);
        assert!(text.contains("lat_requests_total 10"));
        assert!(text.contains("lat_errors_total 1"));
        assert!(text.contains("lat_rps 5.000000"));
        assert!(text.contains("# HELP lat_status_total"));
        assert!(text.contains("lat_status_total{code=\"200\"} 10"));
        assert!(text.contains("lat_info{version="));
    }

    #[test]
    fn token_matching_is_strict() {
        assert!(token_matches(None, None));
        assert!(token_matches(Some("Bearer secret"), Some("secret")));
        assert!(token_matches(Some("bearer secret"), Some("secret")));
        assert!(!token_matches(Some("Bearer other"), Some("secret")));
        assert!(!token_matches(None, Some("secret")));
        assert!(!token_matches(Some("secret"), Some("secret")));
    }
}
