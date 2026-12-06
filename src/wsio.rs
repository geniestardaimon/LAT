use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;

use crate::metrics::WorkerStats;

/// Cap on a single message and frame accepted from the server.
const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
const MAX_FRAME_BYTES: usize = 256 * 1024;

/// One WebSocket worker: connects once, then measures the round trip of every
/// message it sends until the run ends. Ping and pong frames are skipped.
pub async fn worker(
    url: String,
    payload: Arc<String>,
    timeout: Duration,
    end: Instant,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    let mut socket = None;

    while Instant::now() < end {
        if socket.is_none() {
            let config = WebSocketConfig {
                max_message_size: Some(MAX_MESSAGE_BYTES),
                max_frame_size: Some(MAX_FRAME_BYTES),
                ..WebSocketConfig::default()
            };
            match tokio::time::timeout(
                timeout,
                tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), false),
            )
            .await
            {
                Ok(Ok((stream, _))) => socket = Some(stream),
                _ => {
                    stats.record_failure();
                    tokio::time::sleep(Duration::from_millis(20)).await;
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
            Ok(Ok(bytes)) => stats.record_raw_success(101, started.elapsed(), bytes as u64),
            _ => {
                stats.record_failure();
                socket = None;
            }
        }
    }

    stats
}
