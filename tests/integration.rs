use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect};
use axum::routing::{get, post};
use axum::Router;
use bytes::Bytes;
use clap::Parser;
use lat::cli::Cli;
use lat::engine::{self, Config, CookieJar, Mode};
use lat::guard;
use lat::metrics::Summary;

static COOKIE_HITS: AtomicUsize = AtomicUsize::new(0);
static CAPTURE_HITS: AtomicUsize = AtomicUsize::new(0);

async fn token() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"token":"abc123"}"#,
    )
}

async fn use_token(axum::extract::Path(token): axum::extract::Path<String>) -> StatusCode {
    if token == "abc123" {
        CAPTURE_HITS.fetch_add(1, Ordering::Relaxed);
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    }
}

async fn events() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        "event: tick\ndata: one\n\ndata: two\n\ndata: three\n\n",
    )
}

async fn ws_echo(ws: axum::extract::WebSocketUpgrade) -> impl IntoResponse {
    ws.on_upgrade(|mut socket| async move {
        while let Some(Ok(message)) = socket.recv().await {
            if socket.send(message).await.is_err() {
                break;
            }
        }
    })
}

async fn spawn_server() -> SocketAddr {
    let app = Router::new()
        .route("/", get(|| async { "ok" }))
        .route("/redirect", get(|| async { Redirect::temporary("/") }))
        .route("/echo", post(echo))
        .route("/auth", get(auth))
        .route("/cookie", get(cookie))
        .route("/item/{id}", get(item))
        .route("/token", get(token))
        .route("/use/{token}", get(use_token))
        .route("/events", get(events))
        .route("/ws", get(ws_echo));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

async fn auth(headers: HeaderMap) -> StatusCode {
    match headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    {
        Some("Bearer secret") => StatusCode::OK,
        _ => StatusCode::UNAUTHORIZED,
    }
}

async fn cookie(headers: HeaderMap) -> impl IntoResponse {
    let sent = headers
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("session=abc"));
    if sent {
        COOKIE_HITS.fetch_add(1, Ordering::Relaxed);
    }
    let mut response = (StatusCode::OK, "ok").into_response();
    if !sent {
        response.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_static("session=abc; Path=/"),
        );
    }
    response
}

async fn item(axum::extract::Path(id): axum::extract::Path<String>) -> impl IntoResponse {
    if id == "42" || id == "43" {
        (StatusCode::OK, "item")
    } else {
        (StatusCode::NOT_FOUND, "missing")
    }
}

async fn echo(method: Method, headers: HeaderMap, body: String) -> impl IntoResponse {
    let marker = headers
        .get("x-lat")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    if method == Method::POST && marker == "yes" && body == "ping" {
        (StatusCode::OK, "pong")
    } else {
        (StatusCode::BAD_REQUEST, "bad request")
    }
}

fn config(addr: SocketAddr, mode: Mode) -> Config {
    Config {
        interrupt: None,
        uri: format!("http://{addr}/").parse().unwrap(),
        method: hyper::Method::GET,
        headers: Vec::new(),
        base_headers: hyper::HeaderMap::new(),
        auth_value: None,
        body: Bytes::new(),
        timeout: Duration::from_secs(2),
        duration: Duration::from_millis(400),
        started_unix: 0,
        mode,
        plan: None,
        http2_only: false,
        tls: Default::default(),
        proxy: None,
        auth: None,
        cookies: None,
        pinned: Vec::new(),
        ndjson: None,
        prometheus: None,
        prometheus_token: None,
        transport: lat::cli::Transport::Hyper,
        poisson: false,
        slo: None,
        ws: false,
        ws_message: "ping".to_owned(),
        sse: false,
        agents: Vec::new(),
        agent_tokens: Vec::new(),
        agent_fingerprints: Vec::new(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_loop_reports_clean_stats() {
    let addr = spawn_server().await;
    let cfg = Arc::new(config(addr, Mode::Closed { concurrency: 4 }));
    let deadline = Instant::now() + Duration::from_millis(400);

    let summary = engine::run(cfg, deadline, None).await.unwrap();

    assert!(summary.completed > 20, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
    assert!(summary.latency_ms.p99 >= summary.latency_ms.p50);
    assert!(summary.latency_ms.max >= summary.latency_ms.p999);
    assert!(summary.corrected_ms.p50 >= summary.latency_ms.p50);
    assert!(summary.queue_ms.max < 1_000.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_loop_keeps_the_requested_rate() {
    let addr = spawn_server().await;
    let mut base = config(
        addr,
        Mode::Open {
            rate: 100,
            workers: 16,
        },
    );
    base.duration = Duration::from_secs(1);
    let cfg = Arc::new(base);
    let deadline = Instant::now() + Duration::from_secs(1);

    let summary = engine::run(cfg, deadline, None).await.unwrap();

    assert!(summary.completed >= 60, "completed={}", summary.completed);
    assert!(summary.completed <= 130, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
    assert_eq!(summary.dropped, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn progress_channel_delivers_live_samples() {
    let addr = spawn_server().await;
    let cfg = Arc::new(config(addr, Mode::Closed { concurrency: 2 }));
    let deadline = Instant::now() + Duration::from_millis(1_200);
    let (tx, mut rx) = tokio::sync::watch::channel(Summary::empty());

    let runner = tokio::spawn(engine::run(cfg, deadline, Some(tx)));
    rx.changed().await.unwrap();
    let live = rx.borrow_and_update().clone();

    assert!(live.completed > 0, "live sample had no completed requests");
    assert!(live.elapsed_s > 0.0);

    let summary = runner.await.unwrap().unwrap();
    assert!(summary.completed >= live.completed);
    assert!(!summary.timeline.is_empty(), "timeline was not sampled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn redirects_are_counted_not_followed() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("http://{addr}/redirect").parse().unwrap();
    cfg.duration = Duration::from_millis(300);
    let deadline = Instant::now() + Duration::from_millis(300);

    let summary = engine::run(Arc::new(cfg), deadline, None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert_eq!(
        summary.status_codes.get("307").copied().unwrap_or(0),
        summary.completed
    );
    assert!(!summary.status_codes.contains_key("200"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn method_headers_and_body_are_sent() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("http://{addr}/echo").parse().unwrap();
    cfg.method = hyper::Method::POST;
    cfg.headers = vec![("x-lat".to_owned(), "yes".to_owned())];
    cfg.base_headers.insert(
        hyper::header::HeaderName::from_static("x-lat"),
        hyper::header::HeaderValue::from_static("yes"),
    );
    cfg.body = Bytes::from_static(b"ping");
    let deadline = Instant::now() + Duration::from_millis(300);

    let summary = engine::run(Arc::new(cfg), deadline, None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert!(summary.completed > 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
    assert_eq!(summary.bytes, summary.completed * 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bearer_auth_is_sent_on_every_request() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("http://{addr}/auth").parse().unwrap();
    cfg.auth = Some("Bearer secret".to_owned());
    cfg.auth_value = Some(hyper::header::HeaderValue::from_static("Bearer secret"));
    cfg.duration = Duration::from_millis(250);
    let deadline = Instant::now() + Duration::from_millis(250);

    let summary = engine::run(Arc::new(cfg), deadline, None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert!(summary.completed > 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cookie_jar_returns_the_session_cookie() {
    COOKIE_HITS.store(0, Ordering::Relaxed);
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("http://{addr}/cookie").parse().unwrap();
    cfg.cookies = Some(Arc::new(CookieJar::default()));
    cfg.duration = Duration::from_millis(500);
    let deadline = Instant::now() + Duration::from_millis(500);

    let summary = engine::run(Arc::new(cfg), deadline, None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert!(
        COOKIE_HITS.load(Ordering::Relaxed) > 0,
        "the server never saw the stored cookie"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http2_prior_knowledge_works_against_h2c() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.http2_only = true;
    // h2c setup on the slower CI runners needs more than the 300 ms used by
    // the HTTP/1 tests; the assertion is about completing requests, not speed.
    cfg.duration = Duration::from_millis(1500);
    let deadline = Instant::now() + Duration::from_millis(1500);

    let summary = engine::run(Arc::new(cfg), deadline, None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert!(summary.completed > 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scenario_runs_weighted_steps_and_renders_data() {
    let addr = spawn_server().await;
    let dir = std::env::temp_dir().join(format!("lat-scenario-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("data.csv"), "id\n42\n43\n").unwrap();
    let scenario = dir.join("scenario.json");
    std::fs::write(
        &scenario,
        r#"{
            "name": "mixed",
            "warmup": "150ms",
            "ramp": [{"duration": "1s", "rps": 80}],
            "data": "data.csv",
            "steps": [
                {"name": "home", "path": "/", "weight": 1},
                {"name": "item", "path": "/item/{id}", "weight": 2}
            ]
        }"#,
    )
    .unwrap();

    let target_url = format!("http://{addr}/");
    let cli = Cli::parse_from([
        "lat",
        &target_url,
        "--rate",
        "80",
        "--scenario",
        scenario.to_str().unwrap(),
    ]);
    let target = guard::validate(&target_url).unwrap();
    let cfg = Arc::new(Config::from_cli(&cli, &target).unwrap());
    assert_eq!(cfg.duration, Duration::from_secs(1));

    let summary = engine::run(cfg, Instant::now(), None).await.unwrap();

    assert_eq!(summary.transport_errors, 0);
    assert_eq!(summary.steps.len(), 2, "per-step stats missing");
    assert!(summary.steps[0].completed > 0, "home step never ran");
    assert!(summary.steps[1].completed > 0, "item step never ran");
    assert_eq!(summary.steps[1].errors, 0);
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
    let last = summary.timeline.last().expect("timeline is empty");
    assert!(last.second > 0.9, "tail sample missing: {}", last.second);
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captures_variables_and_renders_them_in_later_steps() {
    CAPTURE_HITS.store(0, Ordering::Relaxed);
    let addr = spawn_server().await;
    let dir = std::env::temp_dir().join(format!("lat-capture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let scenario = dir.join("scenario.json");
    std::fs::write(
        &scenario,
        r#"{
            "name": "chained",
            "steps": [
                {"name": "token", "path": "/token", "weight": 40,
                 "expect": {"status": [200], "json": {"token": "abc123"}},
                 "capture": {"id": "json:$.token"}},
                {"name": "use", "path": "/use/${id}", "weight": 1,
                 "expect": {"status": [200]}}
            ]
        }"#,
    )
    .unwrap();

    let target_url = format!("http://{addr}/");
    let cli = Cli::parse_from([
        "lat",
        &target_url,
        "-c",
        "8",
        "-d",
        "1s",
        "--scenario",
        scenario.to_str().unwrap(),
    ]);
    let target = guard::validate(&target_url).unwrap();
    let cfg = Arc::new(Config::from_cli(&cli, &target).unwrap());
    let summary = engine::run(cfg, Instant::now(), None).await.unwrap();

    assert!(summary.steps[0].completed > 0, "token step never ran");
    assert!(summary.steps[1].completed > 0, "chained step never ran");
    assert!(
        CAPTURE_HITS.load(Ordering::Relaxed) > 0,
        "captured token was never used"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_errors_reach_the_error_rate_gate() {
    let app = Router::new().route("/", get(|| async { StatusCode::INTERNAL_SERVER_ERROR }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("server");
    });

    let cfg = Arc::new(config(addr, Mode::Closed { concurrency: 2 }));
    let deadline = Instant::now() + Duration::from_millis(300);
    let summary = engine::run(cfg, deadline, None).await.expect("run");
    assert!(summary.completed > 0);
    assert!(summary.http_errors > 0);
    assert!(lat::threshold::parse("error-rate=0%")
        .unwrap()
        .breached(&summary));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sse_mode_counts_stream_events() {
    let addr = spawn_server().await;
    let mut base = config(addr, Mode::Closed { concurrency: 2 });
    base.uri = format!("http://{addr}/events").parse().unwrap();
    base.sse = true;
    base.duration = Duration::from_millis(800);
    let deadline = Instant::now() + Duration::from_millis(800);

    let summary = engine::run(Arc::new(base), deadline, None)
        .await
        .expect("run");

    assert!(summary.completed >= 3, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ws_mode_round_trips_messages() {
    let addr = spawn_server().await;
    let mut base = config(addr, Mode::Closed { concurrency: 2 });
    base.uri = format!("ws://{addr}/ws").parse().unwrap();
    base.pinned = vec![addr];
    base.ws = true;
    base.duration = Duration::from_millis(800);
    let deadline = Instant::now() + Duration::from_millis(800);

    let summary = engine::run(Arc::new(base), deadline, None)
        .await
        .expect("run");

    assert!(summary.completed >= 5, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn distributed_run_merges_two_agents() {
    let addr = spawn_server().await;
    let token = "shared-secret";
    let identity = lat::agent::identity(None, None).await.unwrap();
    let fingerprint = identity.fingerprint.clone();
    let mut agents = Vec::new();
    for _ in 0..2 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        agents.push(vec![listener.local_addr().unwrap()]);
        tokio::spawn(lat::agent::serve(
            listener,
            identity.clone(),
            Some(token.to_owned()),
            false,
        ));
    }

    let mut base = config(addr, Mode::Closed { concurrency: 4 });
    base.duration = Duration::from_secs(1);
    base.agents = agents.clone();
    base.agent_tokens = vec![token.to_owned()];
    base.agent_fingerprints = vec![fingerprint.clone()];

    let data = lat::agent::run(
        Arc::new(base),
        agents,
        vec![token.to_owned()],
        vec![fingerprint],
        None,
    )
    .await
    .expect("distributed run");
    let summary = data.summary;

    assert!(summary.completed > 10, "completed={}", summary.completed);
    assert_eq!(summary.transport_errors, 0, "transport errors");
    assert_eq!(
        summary.ok, summary.completed,
        "the ok count must survive the merge"
    );
    assert_eq!(
        summary.status_codes.get("200").copied().unwrap_or(0),
        summary.completed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_returns_the_partial_ws_summary() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("ws://{addr}/ws").parse().unwrap();
    cfg.pinned = vec![addr];
    cfg.ws = true;
    cfg.ws_message = "ping".to_owned();
    let flag = Arc::new(AtomicBool::new(false));
    cfg.interrupt = Some(flag.clone());
    // Wait for real progress instead of a fixed sleep: slow CI runners can
    // take longer than 300 ms to establish the first connection.
    let (tx, mut rx) = tokio::sync::watch::channel(Summary::empty());
    let watcher = flag.clone();
    tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            if rx.borrow().completed > 0 {
                watcher.store(true, Ordering::Relaxed);
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let summary = engine::run(Arc::new(cfg), deadline, Some(tx))
        .await
        .unwrap();
    assert!(
        summary.completed > 0,
        "completed={} after the interrupt",
        summary.completed
    );
    assert_eq!(summary.transport_errors, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_returns_the_partial_sse_summary() {
    let addr = spawn_server().await;
    let mut cfg = config(addr, Mode::Closed { concurrency: 2 });
    cfg.uri = format!("http://{addr}/events").parse().unwrap();
    cfg.sse = true;
    let flag = Arc::new(AtomicBool::new(false));
    cfg.interrupt = Some(flag.clone());
    // Wait for real progress instead of a fixed sleep: slow CI runners can
    // take longer than 300 ms to establish the first connection.
    let (tx, mut rx) = tokio::sync::watch::channel(Summary::empty());
    let watcher = flag.clone();
    tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            if rx.borrow().completed > 0 {
                watcher.store(true, Ordering::Relaxed);
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let summary = engine::run(Arc::new(cfg), deadline, Some(tx))
        .await
        .unwrap();
    assert!(
        summary.completed > 0,
        "completed={} after the interrupt",
        summary.completed
    );
    assert_eq!(summary.transport_errors, 0);
}
