use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

use crate::engine::LiveSink;
use crate::metrics::Summary;

pub async fn serve(addr: SocketAddr, sink: Arc<LiveSink>) -> Result<()> {
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("cannot bind the metrics endpoint to {addr}"))?;
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let sink = sink.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let service = service_fn(move |request| {
                let sink = sink.clone();
                async move { Ok::<_, Infallible>(respond(&sink, request)) }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(io, service)
                .await;
        });
    }
}

fn respond(sink: &LiveSink, request: Request<Incoming>) -> Response<Full<Bytes>> {
    if request.uri().path() != "/metrics" {
        return text(StatusCode::NOT_FOUND, "not found\n");
    }
    match sink.latest() {
        Some(summary) => text(StatusCode::OK, &render(&summary)),
        None => text(
            StatusCode::OK,
            "# LAoST has not sampled a measurement yet\n",
        ),
    }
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
        "# HELP laost_info Build information.\n# TYPE laost_info gauge\nlaost_info{{version=\"{}\"}} 1\n",
        env!("CARGO_PKG_VERSION")
    ));
    out.push_str(&format!(
        "# HELP laost_requests_total Requests completed.\n# TYPE laost_requests_total counter\nlaost_requests_total {}\n",
        summary.completed
    ));
    out.push_str(&format!(
        "# HELP laost_errors_total Transport errors and timeouts.\n# TYPE laost_errors_total counter\nlaost_errors_total {}\n",
        summary.transport_errors
    ));
    out.push_str(&format!(
        "# HELP laost_dropped_total Scheduled requests dropped because the queue was full.\n# TYPE laost_dropped_total counter\nlaost_dropped_total {}\n",
        summary.dropped
    ));
    out.push_str(&format!(
        "# HELP laost_bytes_total Response bytes received.\n# TYPE laost_bytes_total counter\nlaost_bytes_total {}\n",
        summary.bytes
    ));
    gauge(
        &mut out,
        "laost_rps",
        "Requests per second over the measured window.",
        summary.rps,
    );
    gauge(
        &mut out,
        "laost_error_rate_percent",
        "Transport error rate in percent.",
        summary.error_rate_percent(),
    );
    gauge(
        &mut out,
        "laost_latency_p50_ms",
        "Median request latency in milliseconds.",
        summary.latency_ms.p50,
    );
    gauge(
        &mut out,
        "laost_latency_p90_ms",
        "90th percentile request latency in milliseconds.",
        summary.latency_ms.p90,
    );
    gauge(
        &mut out,
        "laost_latency_p99_ms",
        "99th percentile request latency in milliseconds.",
        summary.latency_ms.p99,
    );
    gauge(
        &mut out,
        "laost_latency_p999_ms",
        "99.9th percentile request latency in milliseconds.",
        summary.latency_ms.p999,
    );
    gauge(
        &mut out,
        "laost_corrected_p99_ms",
        "99th percentile latency corrected for open-loop queueing in milliseconds.",
        summary.corrected_ms.p99,
    );
    for (code, count) in &summary.status_codes {
        out.push_str(&format!("laost_status_total{{code=\"{code}\"}} {count}\n"));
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
        assert!(text.contains("laost_requests_total 10"));
        assert!(text.contains("laost_errors_total 1"));
        assert!(text.contains("laost_rps 5.000000"));
        assert!(text.contains("laost_status_total{code=\"200\"} 10"));
        assert!(text.contains("laost_info{version="));
    }
}
