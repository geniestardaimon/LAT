//! Minimal HTTP/1.1 transport used by `--transport raw` and `--transport fast`.
//!
//! The default engine runs every request through hyper and records a full set of
//! analytics. `--transport raw` trades that detail for throughput: one prebuilt request,
//! keep-alive sockets and a single latency histogram per worker.

use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use bytes::Buf as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::engine::Config;
use crate::metrics::WorkerStats;

use crate::limits::MAX_HEAD_BYTES;
use crate::limits::MAX_RESPONSE_BYTES;

fn stopped(stop: &Option<Arc<AtomicBool>>) -> bool {
    stop.as_ref()
        .is_some_and(|flag| flag.load(Ordering::Relaxed))
}

pub struct Endpoint {
    pub addr: SocketAddr,
    pub request: Vec<u8>,
    head_only: bool,
    /// Only idempotent methods may be retried after a clean idle close.
    retryable: bool,
}

/// Marker for a keep-alive socket the peer closed before sending any byte of
/// the response. This is the one case a retry is safe and invisible.
#[derive(Debug)]
struct IdleClose;

impl std::fmt::Display for IdleClose {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the peer closed an idle keep-alive connection")
    }
}

impl std::error::Error for IdleClose {}

fn is_interim(head: &Head) -> bool {
    (100..200).contains(&head.status) && head.status != 101
}

/// True when the peer closed a keep-alive socket before sending any response
/// byte. A write to a closed socket surfaces as an I/O error, while a read on
/// one surfaces as [`IdleClose`]; both are safe to retry for idempotent
/// methods.
fn is_idle_close(error: &anyhow::Error) -> bool {
    if error.downcast_ref::<IdleClose>().is_some() {
        return true;
    }
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::UnexpectedEof
        )
    })
}

pub fn build(cfg: &Config) -> Result<Endpoint> {
    if cfg.uri.scheme_str() != Some("http") {
        bail!("the hand-written transport supports http:// targets only");
    }
    let authority = cfg
        .uri
        .authority()
        .context("the target URI needs a host")?
        .to_string();
    let path = cfg
        .uri
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/");
    let addr = cfg
        .pinned
        .first()
        .copied()
        .context("the hand-written transport needs a resolved target address")?;

    let mut request = Vec::with_capacity(256 + cfg.body.len());
    write!(request, "{} {} HTTP/1.1\r\n", cfg.method, path)?;
    write!(request, "Host: {authority}\r\n")?;
    request.extend_from_slice(b"Accept: */*\r\n");
    write!(request, "User-Agent: lat/{}\r\n", env!("CARGO_PKG_VERSION"))?;
    request.extend_from_slice(b"Connection: keep-alive\r\n");
    append_headers(&mut request, &cfg.headers, cfg.auth.as_deref())?;
    if !cfg.body.is_empty() {
        write!(request, "Content-Length: {}\r\n", cfg.body.len())?;
    }
    request.extend_from_slice(b"\r\n");
    request.extend_from_slice(&cfg.body);

    let method = cfg.method.as_str();
    Ok(Endpoint {
        addr,
        request,
        head_only: method.eq_ignore_ascii_case("HEAD"),
        retryable: matches!(
            method,
            "GET" | "HEAD" | "OPTIONS" | "TRACE" | "PUT" | "DELETE"
        ),
    })
}

/// Write caller-supplied headers into the raw request buffer.
///
/// The hyper path parses every header through `HeaderName`/`HeaderValue`; the
/// hand-written transport must do the same or a value such as `a\r\nX: b`
/// injects a second header into the stream.
fn append_headers(
    request: &mut Vec<u8>,
    headers: &[(String, String)],
    auth: Option<&str>,
) -> Result<()> {
    for (name, value) in headers {
        let lowercase = name.to_ascii_lowercase();
        if lowercase == "transfer-encoding" {
            bail!("the raw transport does not support a user-supplied Transfer-Encoding header");
        }
        if matches!(lowercase.as_str(), "host" | "connection" | "content-length") {
            continue;
        }
        let parsed_name = hyper::header::HeaderName::from_bytes(name.as_bytes())
            .context("invalid header name in the raw transport")?;
        let parsed_value = hyper::header::HeaderValue::from_str(value)
            .with_context(|| format!("invalid header value for '{parsed_name}'"))?;
        request.extend_from_slice(parsed_name.as_str().as_bytes());
        request.extend_from_slice(b": ");
        request.extend_from_slice(parsed_value.as_bytes());
        request.extend_from_slice(b"\r\n");
    }
    if let Some(auth) = auth {
        let parsed = hyper::header::HeaderValue::from_str(auth)
            .context("invalid authorization header for the raw transport")?;
        request.extend_from_slice(b"Authorization: ");
        request.extend_from_slice(parsed.as_bytes());
        request.extend_from_slice(b"\r\n");
    }
    Ok(())
}

pub async fn worker(
    endpoint: Arc<Endpoint>,
    timeout: Duration,
    end: Instant,
    stop: Option<Arc<AtomicBool>>,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    let mut buffer: bytes::BytesMut = bytes::BytesMut::with_capacity(64 * 1024);
    let mut stream: Option<TcpStream> = None;

    while Instant::now() < end {
        if stopped(&stop) {
            break;
        }
        let reused = stream.is_some();
        if stream.is_none() {
            let mut connected = None;
            for attempt in 0..3u32 {
                let attempt_budget = end.saturating_duration_since(Instant::now()).min(timeout);
                if attempt_budget.is_zero() {
                    break;
                }
                match tokio::time::timeout(attempt_budget, TcpStream::connect(endpoint.addr)).await
                {
                    Ok(Ok(connection)) => {
                        connected = Some(connection);
                        break;
                    }
                    _ => {
                        if attempt < 2 {
                            let pause = Duration::from_millis(1)
                                .min(end.saturating_duration_since(Instant::now()));
                            if !pause.is_zero() {
                                tokio::time::sleep(pause).await;
                            }
                        }
                    }
                }
            }
            match connected {
                Some(connection) => {
                    let _ = connection.set_nodelay(true);
                    stream = Some(connection);
                }
                None => {
                    if Instant::now() >= end {
                        break;
                    }
                    stats.record_failure();
                    continue;
                }
            }
        }

        let remaining = end.saturating_duration_since(Instant::now()).min(timeout);
        if remaining.is_zero() {
            break;
        }

        let end_bound = remaining < timeout;
        let connection = stream.as_mut().expect("the connection is open");
        let started = Instant::now();
        match tokio::time::timeout(
            remaining,
            roundtrip(
                connection,
                &endpoint.request,
                &mut buffer,
                endpoint.head_only,
                started,
            ),
        )
        .await
        {
            Ok(Ok(done)) => {
                stats.record_raw_success(done.status, started.elapsed(), done.bytes);
                let _ = done.ttfb;
                if done.close {
                    stream = None;
                }
            }
            Ok(Err(error)) => {
                stream = None;
                if reused && endpoint.retryable && is_idle_close(&error) {
                    // The peer closed an idle keep-alive socket before any
                    // response byte. Retrying an idempotent request is safe.
                    continue;
                }
                if Instant::now() >= end {
                    break;
                }
                stats.record_failure();
            }
            Err(_) => {
                stream = None;
                if end_bound || Instant::now() >= end {
                    // The run window closed the in-flight request; this is not
                    // a transport failure.
                    break;
                }
                stats.record_failure();
            }
        }
    }

    stats
}

struct Done {
    status: u16,
    bytes: u64,
    close: bool,
    ttfb: Duration,
}

async fn roundtrip(
    stream: &mut TcpStream,
    request: &[u8],
    buffer: &mut bytes::BytesMut,
    head_only: bool,
    started: Instant,
) -> Result<Done> {
    let ttfb = || started.elapsed();
    stream
        .write_all(request)
        .await
        .context("could not send the request")?;
    buffer.clear();
    let mut parsed: Option<Head> = None;
    let mut head_scanned = 0usize;
    loop {
        if parsed.is_none() {
            parsed = parse_head(buffer, &mut head_scanned)?;
            if let Some(head) = &parsed {
                if is_interim(head) {
                    // 100 Continue / 103 Early Hints: consume the interim head
                    // and keep parsing the real response in this roundtrip.
                    buffer.advance(head.end);
                    parsed = None;
                    head_scanned = 0;
                    continue;
                }
                if head_only {
                    return Ok(Done {
                        status: head.status,
                        bytes: 0,
                        close: head.close,
                        ttfb: ttfb(),
                    });
                }
            }
        }
        if let Some(head) = parsed.as_mut() {
            if let Some((bytes, close)) = body_complete(buffer, head)? {
                return Ok(Done {
                    status: head.status,
                    bytes,
                    close,
                    ttfb: ttfb(),
                });
            }
        }
        if buffer.len() > MAX_RESPONSE_BYTES {
            bail!("the response exceeds 8 MiB");
        }
        let read = stream
            .read_buf(buffer)
            .await
            .context("could not read the response")?;
        if read == 0 {
            if parsed.is_none() && buffer.is_empty() {
                return Err(anyhow::Error::new(IdleClose));
            }
            if let Some(head) = &parsed {
                if matches!(head.mode, BodyMode::UntilClose) {
                    return Ok(Done {
                        status: head.status,
                        bytes: (buffer.len() - head.end) as u64,
                        close: true,
                        ttfb: ttfb(),
                    });
                }
            }
            bail!("the connection closed before the response finished");
        }
    }
}

enum BodyMode {
    Length(u64),
    Chunked,
    UntilClose,
}

struct Head {
    status: u16,
    end: usize,
    mode: BodyMode,
    close: bool,
    /// Cursor for the incremental chunked-body parser.
    chunk_pos: usize,
    /// Bytes counted so far for a chunked body.
    chunk_total: u64,
    /// Set once the terminating zero-size chunk has been seen.
    chunk_trailers: bool,
}

fn parse_head(buffer: &[u8], scanned: &mut usize) -> Result<Option<Head>> {
    let start = scanned.saturating_sub(3).min(buffer.len());
    let head_end = match find(&buffer[start..], b"\r\n\r\n") {
        Some(index) => start + index,
        None => {
            *scanned = buffer.len();
            if buffer.len() > MAX_HEAD_BYTES {
                bail!("the response headers exceed 64 KiB");
            }
            return Ok(None);
        }
    };
    *scanned = 0;
    let head = &buffer[..head_end];
    let mut lines = head
        .split(|byte| *byte == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let status_line = lines.next().unwrap_or_default();
    let status_text = String::from_utf8_lossy(status_line);
    let mut parts = status_text.splitn(3, ' ');
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/1.") {
        bail!("unexpected response line '{}'", status_text);
    }
    let status: u16 = parts
        .next()
        .and_then(|code| code.parse().ok())
        .with_context(|| format!("the response line '{}' carries no status code", status_text))?;
    let http_10 = version == "HTTP/1.0";

    let mut content_length: Option<u64> = None;
    let mut transfer_encoding = false;
    let mut close = false;
    let mut keep_alive = false;
    for line in lines {
        let Some(colon) = line.iter().position(|byte| *byte == b':') else {
            continue;
        };
        let name = trim_ascii(&line[..colon]);
        // Field values may contain obs-text (0x80..=0xFF), which is legal in
        // HTTP/1.1 but not valid UTF-8; keep a lossy rendering instead of
        // rejecting the whole response.
        let value = String::from_utf8_lossy(trim_ascii(&line[colon + 1..]))
            .trim()
            .to_owned();
        if name.eq_ignore_ascii_case(b"content-length") {
            if content_length.is_some() {
                bail!("the response carries duplicate Content-Length headers");
            }
            content_length = Some(
                value
                    .parse()
                    .context("the response carries an invalid Content-Length")?,
            );
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            if transfer_encoding {
                bail!("the response carries duplicate Transfer-Encoding headers");
            }
            // RFC 9112: if Transfer-Encoding is present it wins over
            // Content-Length, and the final coding must be chunked.
            let last = value.rsplit(',').next().unwrap_or_default().trim();
            if !last.eq_ignore_ascii_case("chunked") {
                bail!("the response uses an unsupported Transfer-Encoding '{value}'");
            }
            transfer_encoding = true;
        } else if name.eq_ignore_ascii_case(b"connection") {
            for token in value.split(',') {
                let token = token.trim();
                if token.eq_ignore_ascii_case("close") {
                    close = true;
                } else if token.eq_ignore_ascii_case("keep-alive") {
                    keep_alive = true;
                }
            }
        }
    }
    let mode = if transfer_encoding {
        BodyMode::Chunked
    } else if let Some(length) = content_length {
        BodyMode::Length(length)
    } else {
        // No framing header means the body runs until the peer closes. Such a
        // connection can never be reused, whatever Connection claims.
        close = true;
        BodyMode::UntilClose
    };
    if http_10 && !keep_alive {
        close = true;
    }
    let mode = if status == 204 || status == 304 || status == 101 {
        BodyMode::Length(0)
    } else {
        mode
    };

    Ok(Some(Head {
        status,
        end: head_end + 4,
        mode,
        close,
        chunk_pos: head_end + 4,
        chunk_total: 0,
        chunk_trailers: false,
    }))
}

fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while bytes.first().is_some_and(u8::is_ascii_whitespace) {
        bytes = &bytes[1..];
    }
    while bytes.last().is_some_and(u8::is_ascii_whitespace) {
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

fn body_complete(buffer: &[u8], head: &mut Head) -> Result<Option<(u64, bool)>> {
    match head.mode {
        BodyMode::Length(length) => {
            let needed = head.end.saturating_add(length as usize);
            if buffer.len() < needed {
                Ok(None)
            } else {
                Ok(Some((length, head.close)))
            }
        }
        BodyMode::UntilClose => Ok(None),
        BodyMode::Chunked => {
            chunked_bytes(buffer, head).map(|done| done.map(|bytes| (bytes, head.close)))
        }
    }
}

/// Walk the chunked body incrementally: every call resumes from the stored
/// cursor, so a large body is never re-scanned from the start of the message.
fn chunked_bytes(buffer: &[u8], head: &mut Head) -> Result<Option<u64>> {
    if head.chunk_trailers {
        return Ok(trailers_complete(buffer, head));
    }
    loop {
        let position = head.chunk_pos;
        let line_end = match find(&buffer[position..], b"\r\n") {
            Some(index) => position + index,
            None => return Ok(None),
        };
        let size_text = std::str::from_utf8(&buffer[position..line_end])
            .context("a chunk size is not ASCII")?;
        let size_text = size_text.split(';').next().unwrap_or_default().trim();
        let size = u64::from_str_radix(size_text, 16).context("a chunk size is invalid")?;
        if size > MAX_RESPONSE_BYTES as u64 {
            bail!("a chunk exceeds the 8 MiB response limit");
        }
        let position = line_end
            .checked_add(2)
            .context("a chunk header overflows")?;
        if size == 0 {
            head.chunk_trailers = true;
            head.chunk_pos = position;
            return Ok(trailers_complete(buffer, head));
        }
        let needed = position
            .checked_add(usize::try_from(size).context("a chunk size is too large")?)
            .and_then(|value| value.checked_add(2))
            .context("a chunk size overflows the response buffer")?;
        if buffer.len() < needed {
            head.chunk_pos = position;
            return Ok(None);
        }
        head.chunk_total = head
            .chunk_total
            .checked_add(size)
            .context("the response body size overflows")?;
        head.chunk_pos = needed;
    }
}

fn trailers_complete(buffer: &[u8], head: &Head) -> Option<u64> {
    let position = head.chunk_pos;
    let end = position.saturating_add(2);
    if buffer.len() >= end && &buffer[position..end] == b"\r\n" {
        return Some(head.chunk_total);
    }
    find(&buffer[position..], b"\r\n\r\n").map(|_| head.chunk_total)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Runs the same hand-written HTTP/1.1 loop as [`worker`] but records full
/// analytics: latency, time to first byte, status codes and byte counts.
pub async fn worker_fast(
    endpoint: Arc<Endpoint>,
    timeout: Duration,
    end: Instant,
    stop: Option<Arc<AtomicBool>>,
) -> WorkerStats {
    let mut stats = WorkerStats::new();
    let mut buffer = bytes::BytesMut::with_capacity(64 * 1024);
    let mut stream: Option<TcpStream> = None;

    while Instant::now() < end {
        if stopped(&stop) {
            break;
        }
        let reused = stream.is_some();
        if stream.is_none() {
            let connect_budget = end.saturating_duration_since(Instant::now()).min(timeout);
            if connect_budget.is_zero() {
                break;
            }
            let end_bound = connect_budget < timeout;
            match tokio::time::timeout(connect_budget, TcpStream::connect(endpoint.addr)).await {
                Ok(Ok(connection)) => {
                    let _ = connection.set_nodelay(true);
                    stream = Some(connection);
                }
                _ => {
                    if end_bound {
                        break;
                    }
                    stats.record_failure();
                    continue;
                }
            }
        }
        let remaining = end.saturating_duration_since(Instant::now()).min(timeout);
        if remaining.is_zero() {
            break;
        }
        let end_bound = remaining < timeout;
        let connection = stream.as_mut().expect("the connection is open");
        let started = Instant::now();
        match tokio::time::timeout(
            remaining,
            roundtrip(
                connection,
                &endpoint.request,
                &mut buffer,
                endpoint.head_only,
                started,
            ),
        )
        .await
        {
            Ok(Ok(done)) => {
                let latency = started.elapsed();
                stats.record_success(
                    done.status,
                    latency,
                    done.ttfb,
                    done.bytes,
                    latency,
                    Duration::ZERO,
                );
                if done.close {
                    stream = None;
                }
            }
            Ok(Err(error)) => {
                stream = None;
                if reused && endpoint.retryable && is_idle_close(&error) {
                    continue;
                }
                if Instant::now() >= end {
                    break;
                }
                stats.record_failure();
            }
            Err(_) => {
                stream = None;
                if end_bound || Instant::now() >= end {
                    break;
                }
                stats.record_failure();
            }
        }
    }

    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_header_injection() {
        let headers = vec![("X-Test".to_owned(), "a\r\nSmuggled: b".to_owned())];
        let mut request = Vec::new();
        assert!(append_headers(&mut request, &headers, None).is_err());
        assert!(request.is_empty());
    }

    #[test]
    fn refuses_user_transfer_encoding() {
        let headers = vec![("Transfer-Encoding".to_owned(), "chunked".to_owned())];
        assert!(append_headers(&mut Vec::new(), &headers, None).is_err());
    }

    #[test]
    fn writes_valid_headers_and_authorization() {
        let headers = vec![("X-Test".to_owned(), "ok".to_owned())];
        let mut request = Vec::new();
        append_headers(&mut request, &headers, Some("Bearer t")).unwrap();
        let text = String::from_utf8(request).unwrap();
        assert!(text.contains("x-test: ok\r\n"));
        assert!(text.contains("Authorization: Bearer t\r\n"));
    }

    #[test]
    fn parses_a_content_length_response() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        assert_eq!(head.status, 200);
        let (bytes, close) = body_complete(raw, &mut head).unwrap().unwrap();
        assert_eq!(bytes, 5);
        assert!(!close);
    }

    #[test]
    fn waits_for_a_partial_body() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nhello";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        assert!(body_complete(raw, &mut head).unwrap().is_none());
    }

    #[test]
    fn parses_a_chunked_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        let (bytes, close) = body_complete(raw, &mut head).unwrap().unwrap();
        assert_eq!(bytes, 5);
        assert!(!close);
    }

    #[test]
    fn chunked_parsing_resumes_from_the_cursor() {
        let body = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n4\r\nefgh\r\n0\r\n\r\n";
        let mut head = parse_head(body, &mut 0).unwrap().unwrap();
        let first = head.end + 9;
        assert!(body_complete(&body[..first], &mut head).unwrap().is_none());
        // Two bytes were counted for the first finished chunk and the cursor
        // moved past it; a full re-parse would start over at head.end.
        assert_eq!(head.chunk_total, 4);
        assert!(head.chunk_pos > head.end);
        assert!(body_complete(body, &mut head).unwrap().is_some());
        assert_eq!(head.chunk_total, 8);
    }

    #[test]
    fn interim_heads_are_skipped_before_the_final_response() {
        let mut buffer = bytes::BytesMut::from(
            &b"HTTP/1.1 103 Early Hints\r\nLink: </x>; rel=preload\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nhi"[..],
        );
        let head = loop {
            let head = parse_head(&buffer, &mut 0).unwrap().unwrap();
            if is_interim(&head) {
                buffer.advance(head.end);
                continue;
            }
            break head;
        };
        assert_eq!(head.status, 200);
        assert_eq!(&buffer[head.end..head.end + 2], b"hi");
    }

    #[test]
    fn only_204_304_and_101_are_bodyless() {
        assert!(is_interim(
            &parse_head(b"HTTP/1.1 100 Continue\r\n\r\n", &mut 0)
                .unwrap()
                .unwrap()
        ));
        let mode = |status: &str| {
            let raw = format!("HTTP/1.1 {status}\r\n\r\n");
            parse_head(raw.as_bytes(), &mut 0).unwrap().unwrap().mode
        };
        assert!(matches!(mode("204 No Content"), BodyMode::Length(0)));
        assert!(matches!(mode("304 Not Modified"), BodyMode::Length(0)));
    }

    #[test]
    fn detects_a_closed_connection() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        let (_, close) = body_complete(raw, &mut head).unwrap().unwrap();
        assert!(close);
    }

    #[test]
    fn duplicate_content_length_is_rejected() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nx";
        assert!(parse_head(raw, &mut 0).is_err());
    }

    #[test]
    fn transfer_encoding_wins_over_content_length() {
        let raw =
            b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        assert!(matches!(head.mode, BodyMode::Chunked));
        assert!(body_complete(raw, &mut head).unwrap().is_some());
    }

    #[test]
    fn obs_text_header_values_are_accepted() {
        let raw = b"HTTP/1.1 200 OK\r\nX-Note: caf\xe9\r\nContent-Length: 0\r\n\r\n";
        let mut head = parse_head(raw, &mut 0).unwrap().unwrap();
        assert!(body_complete(raw, &mut head).unwrap().is_some());
    }

    #[test]
    fn unframed_responses_are_close_delimited() {
        let raw = b"HTTP/1.1 200 OK\r\nConnection: keep-alive\r\n\r\nbody";
        let head = parse_head(raw, &mut 0).unwrap().unwrap();
        assert!(head.close);
        assert!(matches!(head.mode, BodyMode::UntilClose));
    }
}
