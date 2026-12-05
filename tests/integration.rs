use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{routing::get, Router};
use bytes::Bytes;
use ldost::engine::{self, Config, Mode};

async fn spawn_server() -> SocketAddr {
    let app = Router::new().route("/", get(|| async { "ok" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

fn config(addr: SocketAddr, mode: Mode) -> Config {
    Config {
        uri: format!("http://{addr}/").parse().unwrap(),
        method: hyper::Method::GET,
        headers: Vec::new(),
        body: Bytes::new(),
        timeout: Duration::from_secs(2),
        duration: Duration::from_millis(400),
        mode,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_loop_reports_clean_stats() {
    let addr = spawn_server().await;
    let cfg = Arc::new(config(addr, Mode::Closed { concurrency: 4 }));
    let deadline = Instant::now() + Duration::from_millis(400);

    let summary = engine::run(cfg, deadline).await.unwrap();

    assert!(summary.completed > 20, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
    assert!(summary.latency_ms.p99 >= summary.latency_ms.p50);
    assert!(summary.latency_ms.max >= summary.latency_ms.p999);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_loop_keeps_the_requested_rate() {
    let addr = spawn_server().await;
    let cfg = Arc::new(config(
        addr,
        Mode::Open {
            rate: 100,
            workers: 16,
        },
    ));
    let deadline = Instant::now() + Duration::from_secs(1);

    let summary = engine::run(cfg, deadline).await.unwrap();

    assert!(summary.completed >= 60, "completed={}", summary.completed);
    assert!(summary.completed <= 130, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
    assert_eq!(summary.dropped, 0);
}
