use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use rustls_pki_types::ServerName;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderName;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

use crate::engine::TlsSettings;
use crate::limits::MAX_FRAME_BYTES;
/// Cap on a single message and frame accepted from the server.
use crate::limits::MAX_MESSAGE_BYTES;
use crate::metrics::WorkerStats;

/// Everything a worker needs to reach the authorized address.
pub struct Target {
    pub url: String,
    pub host: String,
    pub pin: SocketAddr,
    pub secure: bool,
    pub tls: TlsSettings,
    pub headers: Vec<(String, String)>,
    pub auth: Option<String>,
}

pub trait Stream: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Stream for T {}

type BoxedStream = Box<dyn Stream>;
type Socket = tokio_tungstenite::WebSocketStream<BoxedStream>;

fn websocket_config() -> WebSocketConfig {
    // WebSocketConfig is non_exhaustive in tungstenite 0.29, so start from the
    // defaults and override the two limits LAT cares about.
    let mut config = WebSocketConfig::default();
    config.max_message_size = Some(MAX_MESSAGE_BYTES);
    config.max_frame_size = Some(MAX_FRAME_BYTES);
    config
}

fn request_for(
    target: &Target,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    let mut request = target
        .url
        .as_str()
        .into_client_request()
        .context("the WebSocket URL is not a valid request")?;
    let headers = request.headers_mut();
    for (name, value) in &target.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host"
                | "connection"
                | "upgrade"
                | "sec-websocket-key"
                | "sec-websocket-version"
                | "sec-websocket-extensions"
                | "sec-websocket-protocol"
        ) {
            continue;
        }
        let parsed = HeaderName::from_bytes(name.as_bytes())
            .with_context(|| format!("invalid header name '{name}'"))?;
        headers.insert(parsed, value.parse().context("invalid header value")?);
    }
    if let Some(auth) = &target.auth {
        headers.insert(
            HeaderName::from_static("authorization"),
            auth.parse().context("invalid authorization value")?,
        );
    }
    Ok(request)
}

/// Connect to the pinned address and run the WebSocket handshake over it.
async fn connect(target: &Target, tls: Option<&tokio_rustls::TlsConnector>) -> Result<Socket> {
    let request = request_for(target)?;
    let config = Some(websocket_config());
    let tcp = TcpStream::connect(target.pin)
        .await
        .with_context(|| format!("cannot connect to {}", target.pin))?;
    tcp.set_nodelay(true).ok();
    let stream: BoxedStream = if target.secure {
        let connector = tls.context("the TLS connector is not configured")?;
        let server = ServerName::try_from(target.host.clone())
            .context("the WebSocket host is not a valid TLS name")?;
        Box::new(
            connector
                .connect(server, tcp)
                .await
                .context("the WebSocket TLS handshake failed")?,
        )
    } else {
        Box::new(tcp)
    };
    let (socket, _response) = tokio_tungstenite::client_async_with_config(request, stream, config)
        .await
        .context("the WebSocket handshake failed")?;
    Ok(socket)
}

/// One WebSocket worker: connects once, then measures the round trip of every
/// message it sends until the run ends. Ping and pong frames are skipped.
pub async fn worker(
    target: Arc<Target>,
    payload: Arc<String>,
    timeout: Duration,
    end: Instant,
    stop: Option<Arc<AtomicBool>>,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    let mut socket: Option<Socket> = None;
    // Build the TLS configuration once; reconnecting must not reload the
    // native root certificates on every attempt.
    let tls = if target.secure {
        match crate::engine::tls_client_config(&target.tls) {
            Ok(config) => Some(tokio_rustls::TlsConnector::from(Arc::new(config))),
            Err(_) => {
                stats.record_failure();
                return stats;
            }
        }
    } else {
        None
    };
    let mut backoff = Duration::from_millis(100);

    while Instant::now() < end {
        if stop
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            break;
        }
        if socket.is_none() {
            let connect_budget = end.saturating_duration_since(Instant::now()).min(timeout);
            if connect_budget.is_zero() {
                break;
            }
            match tokio::time::timeout(connect_budget, connect(&target, tls.as_ref())).await {
                Ok(Ok(stream)) => {
                    socket = Some(stream);
                    backoff = Duration::from_millis(100);
                }
                _ => {
                    stats.record_failure();
                    let pause = backoff.min(end.saturating_duration_since(Instant::now()));
                    if !pause.is_zero() {
                        tokio::time::sleep(pause).await;
                    }
                    backoff = (backoff * 2).min(Duration::from_secs(5));
                    continue;
                }
            }
        }

        let started = Instant::now();
        let remaining = end.saturating_duration_since(started).min(timeout);
        if remaining.is_zero() {
            break;
        }
        let connection = socket.as_mut().expect("the socket is open");
        let round = tokio::time::timeout(remaining, async {
            connection
                .send(Message::Text(payload.as_str().into()))
                .await?;
            loop {
                match connection.next().await {
                    Some(Ok(Message::Text(text))) => {
                        return Ok::<usize, tokio_tungstenite::tungstenite::Error>(text.len())
                    }
                    Some(Ok(Message::Binary(data))) => return Ok(data.len()),
                    Some(Ok(Message::Ping(_))) => continue,
                    Some(Ok(Message::Pong(_))) => continue,
                    Some(Ok(Message::Frame(_))) => continue,
                    Some(Ok(Message::Close(_))) => {
                        return Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed)
                    }
                    Some(Err(error)) => return Err(error),
                    None => return Err(tokio_tungstenite::tungstenite::Error::ConnectionClosed),
                }
            }
        })
        .await;

        match round {
            Ok(Ok(bytes)) => stats.record_ws_success(started.elapsed(), bytes as u64),
            _ => {
                stats.record_failure();
                socket = None;
            }
        }
    }

    stats
}
