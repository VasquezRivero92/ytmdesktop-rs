use anyhow::{anyhow, Result};
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE, RETRY_AFTER, USER_AGENT};
use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use symphonia::core::io::MediaSource;
use tracing::warn;

const CHUNK_SIZE: usize = 256 * 1024;
const PREFETCH_CHUNK_SIZE: usize = 512 * 1024;
const MAX_PREFETCH_AHEAD: usize = 1536 * 1024;
const MAX_CACHED_CHUNKS: usize = 16;
pub const MAX_RANGE_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_BUFFERED_STREAM_BYTES: usize = 12 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamFetchError {
    InvalidRange {
        start: u64,
        end: u64,
    },
    RangeNotSatisfiable {
        start: u64,
        total: Option<u64>,
    },
    ExpiredOrForbidden {
        status: u16,
    },
    RateLimited {
        retry_after_secs: Option<u64>,
    },
    ServerError {
        status: u16,
        retry_after_secs: Option<u64>,
    },
    UnexpectedStatus {
        status: u16,
    },
    MalformedContentRange(String),
    PayloadTooLarge {
        limit: u64,
    },
    TruncatedBody {
        expected: u64,
        got: u64,
    },
    Cancelled,
    Network(String),
}

impl fmt::Display for StreamFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRange { start, end } => {
                write!(f, "Invalid HTTP range requested: {start}-{end}")
            }
            Self::RangeNotSatisfiable { start, total } => {
                write!(
                    f,
                    "HTTP 416 Range Not Satisfiable at offset {start} (total={total:?})"
                )
            }
            Self::ExpiredOrForbidden { status } => {
                write!(f, "Stream URL expired or forbidden (HTTP {status})")
            }
            Self::RateLimited { retry_after_secs } => {
                write!(
                    f,
                    "Stream rate-limited (HTTP 429, retry_after={retry_after_secs:?}s)"
                )
            }
            Self::ServerError {
                status,
                retry_after_secs,
            } => {
                write!(
                    f,
                    "Stream server error (HTTP {status}, retry_after={retry_after_secs:?}s)"
                )
            }
            Self::UnexpectedStatus { status } => {
                write!(f, "Unexpected HTTP status {status} for range request")
            }
            Self::MalformedContentRange(val) => {
                write!(f, "Malformed Content-Range header: {val}")
            }
            Self::PayloadTooLarge { limit } => {
                write!(f, "HTTP range payload exceeded limit of {limit} bytes")
            }
            Self::TruncatedBody { expected, got } => {
                write!(
                    f,
                    "Truncated HTTP range body: expected {expected} bytes, got {got}"
                )
            }
            Self::Cancelled => write!(f, "Stream request cancelled"),
            Self::Network(msg) => write!(f, "Stream network error: {msg}"),
        }
    }
}

impl std::error::Error for StreamFetchError {}

/// Strips query parameters and embedded userinfo from URLs before logging/errors.
pub fn redact_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(scheme_end) = trimmed.find("://") else {
        return trimmed.split(['?', '#']).next().unwrap_or("").to_string();
    };
    let scheme = &trimmed[..scheme_end + 3];
    let rest = &trimmed[scheme_end + 3..];
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let authority_and_path = &rest[..path_end];
    let sanitized_rest = match authority_and_path.find('/') {
        Some(slash) => {
            let auth = &authority_and_path[..slash];
            let host = auth.rsplit('@').next().unwrap_or(auth);
            format!("{host}{}", &authority_and_path[slash..])
        }
        None => authority_and_path
            .rsplit('@')
            .next()
            .unwrap_or(authority_and_path)
            .to_string(),
    };
    if path_end < rest.len() {
        format!("{scheme}{sanitized_rest}?<redacted>")
    } else {
        format!("{scheme}{sanitized_rest}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParsedContentRange {
    Span {
        start: u64,
        end: u64,
        total: Option<u64>,
    },
    Unsatisfiable {
        total: Option<u64>,
    },
}

fn parse_content_range(raw: &str) -> Result<ParsedContentRange> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .ok_or_else(|| StreamFetchError::MalformedContentRange(trimmed.to_string()))?;
    let (range_part, total_part) = rest
        .split_once('/')
        .ok_or_else(|| StreamFetchError::MalformedContentRange(trimmed.to_string()))?;
    let total = match total_part.trim() {
        "*" => None,
        t => Some(
            t.parse::<u64>()
                .map_err(|_| StreamFetchError::MalformedContentRange(trimmed.to_string()))?,
        ),
    };
    if range_part.trim() == "*" {
        return Ok(ParsedContentRange::Unsatisfiable { total });
    }
    let (start_s, end_s) = range_part
        .split_once('-')
        .ok_or_else(|| StreamFetchError::MalformedContentRange(trimmed.to_string()))?;
    let start = start_s
        .trim()
        .parse::<u64>()
        .map_err(|_| StreamFetchError::MalformedContentRange(trimmed.to_string()))?;
    let end = end_s
        .trim()
        .parse::<u64>()
        .map_err(|_| StreamFetchError::MalformedContentRange(trimmed.to_string()))?;
    if start > end || total.is_some_and(|t| end >= t) {
        return Err(StreamFetchError::MalformedContentRange(trimmed.to_string()).into());
    }
    Ok(ParsedContentRange::Span { start, end, total })
}

fn parse_retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

async fn read_bounded_exact(
    mut reader: reqwest::Response,
    expected: u64,
    limit: u64,
) -> Result<Vec<u8>> {
    if expected > limit {
        return Err(StreamFetchError::PayloadTooLarge { limit }.into());
    }
    let cap = usize::try_from(expected).map_err(|_| StreamFetchError::PayloadTooLarge { limit })?;
    let mut buf = Vec::with_capacity(cap);
    while let Some(chunk) = reader
        .chunk()
        .await
        .map_err(|e| StreamFetchError::Network(e.without_url().to_string()))?
    {
        if chunk.len() > cap - buf.len() {
            return Err(StreamFetchError::PayloadTooLarge { limit: expected }.into());
        }
        buf.extend_from_slice(&chunk);
    }
    let got = buf.len() as u64;
    if got < expected {
        return Err(StreamFetchError::TruncatedBody { expected, got }.into());
    }
    Ok(buf)
}

// Range reads originate on synchronous decoder/proxy workers. One shared
// reactor lets each worker drop an in-flight request without orphaning a thread.
struct RangeTransport {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
}

fn shared_transport() -> Result<&'static RangeTransport> {
    static TRANSPORT: OnceLock<Result<RangeTransport, String>> = OnceLock::new();
    TRANSPORT
        .get_or_init(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("ytmd-range-io")
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .pool_max_idle_per_host(2)
                .build()
                .map_err(|e| e.to_string())?;
            Ok(RangeTransport { runtime, client })
        })
        .as_ref()
        .map_err(|e| anyhow!("{e}"))
}

pub trait RangeFetcher: Send + Sync {
    fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)>;

    fn fetch_until(
        &self,
        start: u64,
        end: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<u8>, Option<u64>)> {
        if cancelled() {
            return Err(StreamFetchError::Cancelled.into());
        }
        self.fetch_range(start, end)
    }
}

pub struct HttpRangeFetcher {
    transport: &'static RangeTransport,
    url: String,
    user_agent: String,
}

impl HttpRangeFetcher {
    pub fn new(url: String, user_agent: String) -> Result<Self> {
        Ok(Self {
            transport: shared_transport()?,
            url,
            user_agent,
        })
    }
}

impl RangeFetcher for HttpRangeFetcher {
    fn fetch_range(&self, start: u64, end: u64) -> Result<(Vec<u8>, Option<u64>)> {
        self.fetch_until(start, end, &|| false)
    }

    fn fetch_until(
        &self,
        start: u64,
        end: u64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(Vec<u8>, Option<u64>)> {
        self.transport.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = async {
                    while !cancelled() {
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                } => Err(StreamFetchError::Cancelled.into()),
                result = self.request(start, end) => result,
            }
        })
    }
}

impl HttpRangeFetcher {
    async fn request(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)> {
        let requested_len = end_inclusive
            .checked_sub(start)
            .and_then(|d| d.checked_add(1))
            .ok_or(StreamFetchError::InvalidRange {
                start,
                end: end_inclusive,
            })?;
        if requested_len > MAX_RANGE_RESPONSE_BYTES {
            return Err(StreamFetchError::PayloadTooLarge {
                limit: MAX_RANGE_RESPONSE_BYTES,
            }
            .into());
        }

        let range_header = format!("bytes={start}-{end_inclusive}");
        let ua = if self.user_agent.is_empty() {
            "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
        } else {
            self.user_agent.as_str()
        };
        let resp = self
            .transport
            .client
            .get(&self.url)
            .header(RANGE, range_header)
            .header(USER_AGENT, ua)
            .send()
            .await
            .map_err(|e| {
                StreamFetchError::Network(format!(
                    "{} ({})",
                    redact_url(&self.url),
                    e.without_url()
                ))
            })?;

        let status = resp.status();
        let status_code = status.as_u16();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let total = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .and_then(|cr| match parse_content_range(cr).ok()? {
                    ParsedContentRange::Unsatisfiable { total } => total,
                    ParsedContentRange::Span { total, .. } => total,
                });
            if start > 0 && total.is_some_and(|t| start >= t) {
                return Ok((Vec::new(), total));
            }
            return Err(StreamFetchError::RangeNotSatisfiable { start, total }.into());
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(StreamFetchError::ExpiredOrForbidden {
                status: status_code,
            }
            .into());
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let retry_after_secs = parse_retry_after_secs(resp.headers());
            return Err(StreamFetchError::RateLimited { retry_after_secs }.into());
        }
        if status.is_server_error() {
            let retry_after_secs = parse_retry_after_secs(resp.headers());
            return Err(StreamFetchError::ServerError {
                status: status_code,
                retry_after_secs,
            }
            .into());
        }

        if status == reqwest::StatusCode::PARTIAL_CONTENT {
            let cr_raw = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    StreamFetchError::MalformedContentRange("missing Content-Range".to_string())
                })?;
            let (cr_start, cr_end, total) = match parse_content_range(cr_raw)? {
                ParsedContentRange::Span { start, end, total } => (start, end, total),
                ParsedContentRange::Unsatisfiable { .. } => {
                    return Err(StreamFetchError::MalformedContentRange(cr_raw.to_string()).into())
                }
            };
            if cr_start != start || cr_end > end_inclusive {
                return Err(StreamFetchError::MalformedContentRange(cr_raw.to_string()).into());
            }
            if cr_end < end_inclusive && total != Some(cr_end + 1) {
                return Err(StreamFetchError::MalformedContentRange(cr_raw.to_string()).into());
            }
            let expected = cr_end - cr_start + 1;
            let bytes = read_bounded_exact(resp, expected, MAX_RANGE_RESPONSE_BYTES).await?;
            return Ok((bytes, total));
        }

        if status == reqwest::StatusCode::OK {
            if start != 0 {
                return Err(StreamFetchError::UnexpectedStatus { status: 200 }.into());
            }
            let cl = resp
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .ok_or(StreamFetchError::PayloadTooLarge {
                    limit: requested_len.min(MAX_RANGE_RESPONSE_BYTES),
                })?;
            let max_allowed = requested_len.min(MAX_RANGE_RESPONSE_BYTES);
            let bytes = read_bounded_exact(resp, cl, max_allowed).await?;
            return Ok((bytes, Some(cl)));
        }

        Err(StreamFetchError::UnexpectedStatus {
            status: status_code,
        }
        .into())
    }
}

struct StreamBufferState {
    data: Vec<u8>,
    base_offset: u64,
    read_pos: u64,
    total_len: Option<u64>,
    finished: bool,
    error: Option<String>,
    prefetch_running: bool,
}

/// Sequential HTTP stream with a bounded sliding-window prefetch buffer and retries.
/// Eliminates network stalls inside the audio decode loop without truncating streams
/// larger than `MAX_BUFFERED_STREAM_BYTES`.
pub struct BufferedHttpStream {
    fetcher: Arc<dyn RangeFetcher>,
    shared: Arc<(Mutex<StreamBufferState>, Condvar)>,
    pos: u64,
    cancel: Arc<AtomicBool>,
}

impl BufferedHttpStream {
    pub fn open_url(
        url: String,
        user_agent: String,
        known_len: Option<u64>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self> {
        let fetcher = Arc::new(HttpRangeFetcher::new(url, user_agent)?);
        Self::new(fetcher, known_len, cancel)
    }

    pub fn new<F: RangeFetcher + 'static>(
        fetcher: Arc<F>,
        known_len: Option<u64>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self> {
        if cancel.load(Ordering::Acquire) {
            return Err(anyhow!("Stream cancelled before initial fetch"));
        }
        let fetcher_dyn: Arc<dyn RangeFetcher> = fetcher;
        let first_end = (CHUNK_SIZE as u64).saturating_sub(1);
        let (mut first_chunk, detected_len) =
            fetcher_dyn.fetch_until(0, first_end, &|| cancel.load(Ordering::Acquire))?;
        let total_len = detected_len.or(known_len);
        let first_len = first_chunk.len() as u64;
        let already_done =
            total_len.map(|t| first_len >= t).unwrap_or(false) || first_chunk.len() < CHUNK_SIZE;
        if !already_done {
            if let Some(t) = total_len {
                let target_cap = (t.min(MAX_PREFETCH_AHEAD as u64)) as usize;
                if first_chunk.capacity() < target_cap {
                    first_chunk.reserve(target_cap - first_chunk.len());
                }
            }
        }

        let shared = Arc::new((
            Mutex::new(StreamBufferState {
                data: first_chunk,
                base_offset: 0,
                read_pos: 0,
                total_len,
                finished: already_done,
                error: None,
                prefetch_running: false,
            }),
            Condvar::new(),
        ));

        let stream = Self {
            fetcher: fetcher_dyn,
            shared,
            pos: 0,
            cancel,
        };
        if !already_done {
            stream.ensure_prefetch_running();
        }
        Ok(stream)
    }

    pub fn clone_at_start(&self) -> Self {
        Self {
            fetcher: self.fetcher.clone(),
            shared: self.shared.clone(),
            pos: 0,
            cancel: self.cancel.clone(),
        }
    }

    pub fn total_len(&self) -> Option<u64> {
        let (lock, _) = &*self.shared;
        lock.lock().ok().and_then(|g| g.total_len)
    }

    pub fn has_error(&self) -> bool {
        let (lock, _) = &*self.shared;
        lock.lock().ok().map(|g| g.error.is_some()).unwrap_or(false)
    }

    pub fn buffered_bytes(&self) -> usize {
        let (lock, _) = &*self.shared;
        lock.lock().map(|g| g.data.len()).unwrap_or(0)
    }

    fn ensure_prefetch_running(&self) {
        let (lock, _) = &*self.shared;
        let should_spawn = {
            let mut guard = lock.lock().unwrap();
            if !guard.prefetch_running && !guard.finished && guard.error.is_none() {
                guard.prefetch_running = true;
                true
            } else {
                false
            }
        };
        if should_spawn {
            let fetcher = self.fetcher.clone();
            let shared = self.shared.clone();
            let cancel = self.cancel.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("ytmd-prefetch-thread".into())
                .spawn(move || {
                    prefetch_loop(fetcher, shared, cancel);
                })
            {
                let mut guard = lock.lock().unwrap();
                guard.prefetch_running = false;
                guard.error = Some(format!("Failed to spawn prefetch thread: {err}"));
                let (_, cvar) = &*self.shared;
                cvar.notify_all();
            }
        }
    }
}

fn prefetch_loop(
    fetcher: Arc<dyn RangeFetcher>,
    shared: Arc<(Mutex<StreamBufferState>, Condvar)>,
    cancel: Arc<AtomicBool>,
) {
    let (lock, cvar) = &*shared;

    loop {
        if cancel.load(Ordering::Relaxed) {
            let mut guard = lock.lock().unwrap();
            guard.prefetch_running = false;
            cvar.notify_all();
            break;
        }

        let (offset, total_len, chunk_budget) = {
            let mut guard = lock.lock().unwrap();
            loop {
                if cancel.load(Ordering::Relaxed) || guard.finished || guard.error.is_some() {
                    guard.prefetch_running = false;
                    cvar.notify_all();
                    return;
                }

                // Evict already-consumed bytes from the front of the sliding window
                // before checking buffer capacity so long streams never hit a false EOF.
                let consumed = guard.read_pos.saturating_sub(guard.base_offset) as usize;
                let evict = consumed.min(guard.data.len());
                if evict > 0
                    && (guard.data.len() >= MAX_BUFFERED_STREAM_BYTES
                        || guard.data.len() + PREFETCH_CHUNK_SIZE > MAX_BUFFERED_STREAM_BYTES)
                {
                    guard.data.drain(..evict);
                    guard.base_offset += evict as u64;
                }

                let next_offset = guard.base_offset + guard.data.len() as u64;
                if let Some(t) = guard.total_len {
                    if next_offset >= t {
                        guard.finished = true;
                        guard.prefetch_running = false;
                        cvar.notify_all();
                        return;
                    }
                }

                let free_space = MAX_BUFFERED_STREAM_BYTES.saturating_sub(guard.data.len());
                let ahead = next_offset.saturating_sub(guard.read_pos);
                if free_space > 0 && ahead < MAX_PREFETCH_AHEAD as u64 {
                    break (
                        next_offset,
                        guard.total_len,
                        free_space.min(PREFETCH_CHUNK_SIZE),
                    );
                }

                let (new_guard, _) = cvar
                    .wait_timeout(guard, Duration::from_millis(100))
                    .unwrap();
                guard = new_guard;
            }
        };

        let mut end = offset + (chunk_budget as u64) - 1;
        if let Some(t) = total_len {
            end = end.min(t - 1);
        }
        let requested_len = end - offset + 1;

        let mut fetched: Option<(Vec<u8>, Option<u64>)> = None;
        let mut last_err = None;
        for attempt in 0..3 {
            if cancel.load(Ordering::Relaxed) {
                let mut guard = lock.lock().unwrap();
                guard.prefetch_running = false;
                cvar.notify_all();
                return;
            }
            match fetcher.fetch_until(offset, end, &|| cancel.load(Ordering::Acquire)) {
                Ok(res) => {
                    fetched = Some(res);
                    break;
                }
                Err(e) => {
                    let msg = e.to_string();
                    warn!(
                        "Prefetch range {offset}-{end} attempt {} failed: {msg}",
                        attempt + 1
                    );
                    let is_forbidden = e.downcast_ref::<StreamFetchError>().is_some_and(|se| {
                        matches!(se, StreamFetchError::ExpiredOrForbidden { .. })
                    }) || msg.contains("403");
                    last_err = Some(msg);
                    if is_forbidden {
                        break;
                    }
                    sleep_cancellable(Duration::from_millis(300), &cancel);
                }
            }
        }

        match fetched {
            Some((chunk, detected_len)) => {
                let mut guard = lock.lock().unwrap();
                // If a seek reset the sliding window while this range was in flight, discard it.
                if guard.base_offset + guard.data.len() as u64 != offset {
                    continue;
                }
                if let (Some(existing), Some(new_len)) = (guard.total_len, detected_len) {
                    if existing != new_len {
                        guard.error = Some(format!(
                            "Stream representation changed: expected total {existing}, got {new_len}"
                        ));
                        guard.prefetch_running = false;
                        cvar.notify_all();
                        return;
                    }
                }
                if guard.total_len.is_none() {
                    guard.total_len = detected_len;
                }
                let chunk_len = chunk.len() as u64;
                guard.data.extend_from_slice(&chunk);
                let buffered_end = guard.base_offset + guard.data.len() as u64;
                if chunk_len == 0
                    || chunk_len < requested_len
                    || guard.total_len.map(|t| buffered_end >= t).unwrap_or(false)
                {
                    guard.finished = true;
                    guard.prefetch_running = false;
                    cvar.notify_all();
                    return;
                }
                cvar.notify_all();
            }
            None => {
                let mut guard = lock.lock().unwrap();
                guard.error = last_err;
                guard.prefetch_running = false;
                cvar.notify_all();
                break;
            }
        }
    }
}

impl Read for BufferedHttpStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();

        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Stream cancelled",
                ));
            }

            let window_end = guard.base_offset + guard.data.len() as u64;
            if self.pos < guard.base_offset || self.pos > window_end + MAX_PREFETCH_AHEAD as u64 {
                // Reposition sliding window when reading outside the retained range.
                guard.data.clear();
                guard.base_offset = self.pos;
                guard.read_pos = self.pos;
                guard.finished = false;
                cvar.notify_all();
            }

            let window_end = guard.base_offset + guard.data.len() as u64;
            if self.pos >= guard.base_offset && self.pos < window_end {
                let idx = (self.pos - guard.base_offset) as usize;
                let avail = &guard.data[idx..];
                let n = avail.len().min(buf.len());
                buf[..n].copy_from_slice(&avail[..n]);
                self.pos += n as u64;
                if self.pos > guard.read_pos {
                    guard.read_pos = self.pos;
                    cvar.notify_all();
                }
                return Ok(n);
            }
            if let Some(ref err) = guard.error {
                return Err(io::Error::other(err.clone()));
            }
            if guard.finished {
                return Ok(0);
            }
            if !guard.prefetch_running {
                drop(guard);
                self.ensure_prefetch_running();
                guard = lock.lock().unwrap();
                continue;
            }
            let (new_guard, _) = cvar
                .wait_timeout(guard, Duration::from_millis(200))
                .unwrap();
            guard = new_guard;
        }
    }
}

impl Seek for BufferedHttpStream {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let (lock, cvar) = &*self.shared;
        let need_prefetch = {
            let mut guard = lock.lock().unwrap();

            let target: i64 = match style {
                SeekFrom::Start(offset) => offset as i64,
                SeekFrom::Current(delta) => self.pos as i64 + delta,
                SeekFrom::End(delta) => {
                    let len = guard
                        .total_len
                        .unwrap_or(guard.base_offset + guard.data.len() as u64)
                        as i64;
                    len + delta
                }
            };

            if target < 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Seek before start of stream",
                ));
            }

            let mut target_u64 = target as u64;
            if let Some(total) = guard.total_len {
                target_u64 = target_u64.min(total);
            }

            let window_end = guard.base_offset + guard.data.len() as u64;
            if target_u64 < guard.base_offset || target_u64 > window_end + MAX_PREFETCH_AHEAD as u64
            {
                guard.data.clear();
                guard.base_offset = target_u64;
                guard.read_pos = target_u64;
                guard.finished = false;
            } else if target_u64 > guard.read_pos {
                guard.read_pos = target_u64;
            }
            self.pos = target_u64;
            cvar.notify_all();
            !guard.prefetch_running && !guard.finished && guard.error.is_none()
        };

        if need_prefetch {
            self.ensure_prefetch_running();
        }
        Ok(self.pos)
    }
}

impl MediaSource for BufferedHttpStream {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len()
    }
}

pub struct PagedStreamReader<F: RangeFetcher> {
    fetcher: F,
    pos: u64,
    total_len: Option<u64>,
    eof_pos: Option<u64>,
    cache: HashMap<u64, Vec<u8>>,
    lru: Vec<u64>,
    cancel: Arc<AtomicBool>,
}

impl PagedStreamReader<HttpRangeFetcher> {
    pub fn open_url(
        url: String,
        user_agent: String,
        known_len: Option<u64>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Self> {
        let fetcher = HttpRangeFetcher::new(url, user_agent)?;
        Self::new(fetcher, known_len, cancel)
    }
}

impl<F: RangeFetcher> PagedStreamReader<F> {
    pub fn new(fetcher: F, known_len: Option<u64>, cancel: Arc<AtomicBool>) -> Result<Self> {
        if cancel.load(Ordering::Acquire) {
            return Err(anyhow!("Stream cancelled before initial fetch"));
        }
        let first_end = (CHUNK_SIZE as u64).saturating_sub(1);
        let (first_chunk, detected_len) =
            fetcher.fetch_until(0, first_end, &|| cancel.load(Ordering::Acquire))?;
        let total_len = detected_len.or(known_len);
        let eof_pos = if first_chunk.len() < CHUNK_SIZE {
            Some(first_chunk.len() as u64)
        } else {
            None
        };

        let mut cache = HashMap::new();
        cache.insert(0, first_chunk);

        Ok(Self {
            fetcher,
            pos: 0,
            total_len,
            eof_pos,
            cache,
            lru: vec![0],
            cancel,
        })
    }

    pub fn total_len(&self) -> Option<u64> {
        self.total_len.or(self.eof_pos)
    }

    pub fn cached_bytes(&self) -> usize {
        self.cache.values().map(|v| v.len()).sum()
    }

    fn get_chunk(&mut self, chunk_idx: u64) -> io::Result<&[u8]> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Stream cancelled",
            ));
        }
        if !self.cache.contains_key(&chunk_idx) {
            let start = chunk_idx * CHUNK_SIZE as u64;
            if self.total_len.or(self.eof_pos).is_some_and(|t| start >= t) {
                return Ok(&[]);
            }
            let end = match self.total_len {
                Some(t) => (start + CHUNK_SIZE as u64 - 1).min(t - 1),
                None => start + CHUNK_SIZE as u64 - 1,
            };
            let requested_len = end - start + 1;
            let mut last_err = None;
            let mut fetched: Option<(Vec<u8>, Option<u64>)> = None;
            for attempt in 0..3 {
                if self.cancel.load(Ordering::Acquire) {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Stream cancelled",
                    ));
                }
                match self
                    .fetcher
                    .fetch_until(start, end, &|| self.cancel.load(Ordering::Acquire))
                {
                    Ok(res) => {
                        fetched = Some(res);
                        break;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        let is_forbidden = e.downcast_ref::<StreamFetchError>().is_some_and(|se| {
                            matches!(se, StreamFetchError::ExpiredOrForbidden { .. })
                        }) || msg.contains("403");
                        last_err = Some(e);
                        if is_forbidden || attempt == 2 {
                            break;
                        }
                        sleep_cancellable(Duration::from_millis(150), &self.cancel);
                    }
                }
            }
            let (data, detected_len) = match fetched {
                Some(res) => res,
                None => {
                    return Err(io::Error::other(
                        last_err.unwrap_or_else(|| anyhow!("HTTP range request failed")),
                    ));
                }
            };
            if let (Some(existing), Some(new_len)) = (self.total_len, detected_len) {
                if existing != new_len {
                    return Err(io::Error::other(StreamFetchError::MalformedContentRange(
                        format!(
                            "Stream representation changed: expected {existing}, got {new_len}"
                        ),
                    )));
                }
            }
            if self.total_len.is_none() {
                self.total_len = detected_len;
            }
            if (data.len() as u64) < requested_len {
                self.eof_pos = Some(start + data.len() as u64);
            }

            if self.cache.len() >= MAX_CACHED_CHUNKS {
                if let Some(oldest) = self.lru.first().copied() {
                    self.lru.remove(0);
                    self.cache.remove(&oldest);
                }
            }
            self.cache.insert(chunk_idx, data);
            self.lru.push(chunk_idx);
        }
        Ok(self
            .cache
            .get(&chunk_idx)
            .map(|v| v.as_slice())
            .unwrap_or(&[]))
    }
}

impl<F: RangeFetcher> Read for PagedStreamReader<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Stream cancelled",
            ));
        }
        if buf.is_empty()
            || self
                .total_len
                .or(self.eof_pos)
                .is_some_and(|t| self.pos >= t)
        {
            return Ok(0);
        }
        let chunk_idx = self.pos / CHUNK_SIZE as u64;
        let offset_in_chunk = (self.pos % CHUNK_SIZE as u64) as usize;
        let chunk = self.get_chunk(chunk_idx)?;
        if offset_in_chunk >= chunk.len() {
            return Ok(0);
        }
        let avail = &chunk[offset_in_chunk..];
        let to_copy = avail.len().min(buf.len());
        buf[..to_copy].copy_from_slice(&avail[..to_copy]);
        self.pos += to_copy as u64;
        Ok(to_copy)
    }
}

impl<F: RangeFetcher> Seek for PagedStreamReader<F> {
    fn seek(&mut self, style: SeekFrom) -> io::Result<u64> {
        let known_total = self.total_len.or(self.eof_pos);
        let new_pos: i64 = match style {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let total = known_total.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Cannot seek from end when total stream length is unknown",
                    )
                })?;
                total as i64 + delta
            }
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Seek before start of stream",
            ));
        }
        let mut target = new_pos as u64;
        if let Some(total) = known_total {
            target = target.min(total);
        }
        self.pos = target;
        Ok(self.pos)
    }
}

impl<F: RangeFetcher> MediaSource for PagedStreamReader<F> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.total_len.or(self.eof_pos)
    }
}

fn sleep_cancellable(duration: Duration, cancel: &AtomicBool) {
    let mut remaining = duration;
    let step = Duration::from_millis(25);
    while !remaining.is_zero() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let slice = remaining.min(step);
        std::thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemFetcher {
        data: Vec<u8>,
    }

    impl RangeFetcher for MemFetcher {
        fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)> {
            let s = start as usize;
            let e = (end_inclusive as usize + 1).min(self.data.len());
            Ok((self.data[s..e].to_vec(), Some(self.data.len() as u64)))
        }
    }

    #[test]
    fn paged_reader_reads_and_seeks_across_chunks() {
        let total = CHUNK_SIZE * 2 + 123;
        let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut reader =
            PagedStreamReader::new(MemFetcher { data: data.clone() }, None, cancel).unwrap();

        assert!(reader.is_seekable());
        assert_eq!(reader.byte_len(), Some(total as u64));
        assert_eq!(reader.total_len(), Some(total as u64));

        let mut out = vec![0u8; 50];
        reader
            .seek(SeekFrom::Start(CHUNK_SIZE as u64 + 10))
            .unwrap();
        let n = reader.read(&mut out).unwrap();
        assert_eq!(n, 50);
        assert_eq!(&out[..], &data[CHUNK_SIZE + 10..CHUNK_SIZE + 60]);

        let end_pos = reader.seek(SeekFrom::End(-10)).unwrap();
        assert_eq!(end_pos, (total - 10) as u64);
    }

    #[test]
    fn buffered_stream_prefetches_full_payload() {
        let total = CHUNK_SIZE * 3 + 777;
        let data: Vec<u8> = (0..total).map(|i| (i % 241) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut stream = BufferedHttpStream::new(
            Arc::new(MemFetcher { data: data.clone() }),
            Some(total as u64),
            cancel,
        )
        .unwrap();

        let mut read_back = Vec::new();
        stream.read_to_end(&mut read_back).unwrap();
        assert_eq!(read_back.len(), data.len());
        assert_eq!(read_back, data);

        let mut cloned = stream.clone_at_start();
        let mut head = [0u8; 16];
        cloned.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], &data[..16]);
    }

    #[test]
    fn buffered_stream_seek_past_prefetch_ahead_does_not_deadlock() {
        let total = MAX_PREFETCH_AHEAD + CHUNK_SIZE * 2;
        let data: Vec<u8> = (0..total).map(|i| (i % 239) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut stream = BufferedHttpStream::new(
            Arc::new(MemFetcher { data: data.clone() }),
            Some(total as u64),
            cancel,
        )
        .unwrap();

        let seek_offset = MAX_PREFETCH_AHEAD + CHUNK_SIZE;
        let pos = stream.seek(SeekFrom::Start(seek_offset as u64)).unwrap();
        assert_eq!(pos, seek_offset as u64);

        let mut buf = [0u8; 64];
        stream.read_exact(&mut buf).unwrap();
        assert_eq!(&buf[..], &data[seek_offset..seek_offset + 64]);
    }

    #[test]
    fn paged_reader_aborts_when_cancelled() {
        let total = CHUNK_SIZE * 2;
        let data: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut reader = PagedStreamReader::new(MemFetcher { data }, None, cancel.clone()).unwrap();

        cancel.store(true, Ordering::Release);
        reader.seek(SeekFrom::Start(CHUNK_SIZE as u64)).unwrap();
        let mut buf = [0u8; 16];
        let err = reader.read(&mut buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
    }

    fn spawn_single_http_response(response: Vec<u8>) -> String {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let _ = stream.write_all(&response);
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/audio.m4a?sig=secret_token_123")
    }

    #[test]
    fn http_range_validates_206_normal_and_final_chunk() {
        let url1 = spawn_single_http_response(
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/10\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd"
                .to_vec(),
        );
        let fetcher1 = HttpRangeFetcher::new(url1, String::new()).unwrap();
        let (bytes, total) = fetcher1.fetch_range(0, 3).unwrap();
        assert_eq!(bytes, b"abcd");
        assert_eq!(total, Some(10));

        // Final short chunk: end < end_inclusive is valid only when total == end + 1.
        let url2 = spawn_single_http_response(
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 8-9/10\r\nContent-Length: 2\r\nConnection: close\r\n\r\nij"
                .to_vec(),
        );
        let fetcher2 = HttpRangeFetcher::new(url2, String::new()).unwrap();
        let (bytes2, total2) = fetcher2.fetch_range(8, 15).unwrap();
        assert_eq!(bytes2, b"ij");
        assert_eq!(total2, Some(10));
    }

    #[test]
    fn http_range_rejects_mismatched_content_range_and_truncated_body() {
        let url_bad_offset = spawn_single_http_response(
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-4/10\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbcde"
                .to_vec(),
        );
        let f1 = HttpRangeFetcher::new(url_bad_offset, String::new()).unwrap();
        let err1 = f1.fetch_range(0, 3).unwrap_err();
        assert!(matches!(
            err1.downcast_ref::<StreamFetchError>(),
            Some(StreamFetchError::MalformedContentRange(_))
        ));

        let url_truncated = spawn_single_http_response(
            b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/10\r\nContent-Length: 4\r\nConnection: close\r\n\r\nab"
                .to_vec(),
        );
        let f2 = HttpRangeFetcher::new(url_truncated, String::new()).unwrap();
        let err2 = f2.fetch_range(0, 3).unwrap_err();
        assert!(
            matches!(
                err2.downcast_ref::<StreamFetchError>(),
                Some(StreamFetchError::TruncatedBody { .. } | StreamFetchError::Network(_))
            ),
            "unexpected error: {err2:?}"
        );
    }

    #[test]
    fn http_range_rejects_oversized_206_and_unbounded_200() {
        let url_200_non_zero = spawn_single_http_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd".to_vec(),
        );
        let f1 = HttpRangeFetcher::new(url_200_non_zero, String::new()).unwrap();
        let err1 = f1.fetch_range(4, 7).unwrap_err();
        assert!(matches!(
            err1.downcast_ref::<StreamFetchError>(),
            Some(StreamFetchError::UnexpectedStatus { status: 200 })
        ));

        let url_200_oversized = spawn_single_http_response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nabcd".to_vec(),
        );
        let f2 = HttpRangeFetcher::new(url_200_oversized, String::new()).unwrap();
        let err2 = f2.fetch_range(0, 3).unwrap_err();
        assert!(matches!(
            err2.downcast_ref::<StreamFetchError>(),
            Some(StreamFetchError::PayloadTooLarge { limit: 4 })
        ));
    }

    #[test]
    fn http_range_handles_416_eof_vs_invalid_and_redacts_urls() {
        assert_eq!(
            redact_url(
                "https://user:pass@rr1---sn.googlevideo.com/videoplayback?expire=123&sig=abc"
            ),
            "https://rr1---sn.googlevideo.com/videoplayback?<redacted>"
        );

        let url_416_eof = spawn_single_http_response(
            b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */100\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
        );
        let f1 = HttpRangeFetcher::new(url_416_eof, String::new()).unwrap();
        let (bytes, total) = f1.fetch_range(100, 199).unwrap();
        assert!(bytes.is_empty());
        assert_eq!(total, Some(100));

        // 416 when start < total must error rather than masquerading as EOF.
        let url_416_bad = spawn_single_http_response(
            b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */200\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_vec(),
        );
        let f2 = HttpRangeFetcher::new(url_416_bad, String::new()).unwrap();
        let err = f2.fetch_range(100, 199).unwrap_err();
        assert!(matches!(
            err.downcast_ref::<StreamFetchError>(),
            Some(StreamFetchError::RangeNotSatisfiable {
                start: 100,
                total: Some(200)
            })
        ));
    }

    struct UnknownLenMemFetcher {
        data: Vec<u8>,
    }

    impl RangeFetcher for UnknownLenMemFetcher {
        fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)> {
            let s = (start as usize).min(self.data.len());
            let e = (end_inclusive as usize + 1).min(self.data.len());
            Ok((self.data[s..e].to_vec(), None))
        }
    }

    struct ChangingLenFetcher {
        data: Vec<u8>,
    }

    impl RangeFetcher for ChangingLenFetcher {
        fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)> {
            let s = start as usize;
            let e = (end_inclusive as usize + 1).min(self.data.len());
            let reported = if start == 0 {
                self.data.len() as u64
            } else {
                self.data.len() as u64 + 1024
            };
            Ok((self.data[s..e].to_vec(), Some(reported)))
        }
    }

    #[test]
    fn buffered_stream_100_mib_preserves_bytes_with_bounded_window() {
        const LEN: u64 = 100 * 1024 * 1024 + 137;
        struct GeneratedRange;
        impl RangeFetcher for GeneratedRange {
            fn fetch_range(&self, start: u64, end: u64) -> Result<(Vec<u8>, Option<u64>)> {
                let data = (start..end.saturating_add(1).min(LEN))
                    .map(|i| (i % 251) as u8)
                    .collect();
                Ok((data, Some(LEN)))
            }
        }

        let mut stream = BufferedHttpStream::new(
            Arc::new(GeneratedRange),
            Some(LEN),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let mut offset = 0u64;
        let mut chunk = vec![0; 65521];
        loop {
            let n = stream.read(&mut chunk).unwrap();
            assert!(stream.buffered_bytes() <= MAX_BUFFERED_STREAM_BYTES);
            if n == 0 {
                break;
            }
            assert!(chunk[..n]
                .iter()
                .enumerate()
                .all(|(i, &v)| v == ((offset + i as u64) % 251) as u8));
            offset += n as u64;
        }
        assert_eq!(offset, LEN);
        for pos in [0, LEN / 2, LEN - 123] {
            stream.seek(SeekFrom::Start(pos)).unwrap();
            stream.read_exact(&mut chunk[..123]).unwrap();
            assert!(chunk[..123]
                .iter()
                .enumerate()
                .all(|(i, &v)| v == ((pos + i as u64) % 251) as u8));
            assert!(stream.buffered_bytes() <= MAX_BUFFERED_STREAM_BYTES);
        }
    }

    #[test]
    fn buffered_stream_respects_ram_budget_cap_without_truncating() {
        let total = 20 * 1024 * 1024 + 1337;
        let data: Vec<u8> = (0..total).map(|i| ((i * 31) % 251) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut stream = BufferedHttpStream::new(
            Arc::new(MemFetcher { data: data.clone() }),
            Some(total as u64),
            cancel,
        )
        .unwrap();

        let mut out = Vec::with_capacity(total);
        let mut chunk = [0u8; 64 * 1024];
        let mut max_buffered = 0usize;
        loop {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
            max_buffered = max_buffered.max(stream.buffered_bytes());
        }
        assert!(max_buffered <= MAX_BUFFERED_STREAM_BYTES);
        assert!(stream.buffered_bytes() <= MAX_BUFFERED_STREAM_BYTES);
        assert_eq!(out.len(), data.len());
        assert_eq!(out, data);
    }

    #[test]
    fn buffered_stream_20mib_unknown_length_and_backward_seek() {
        let total = 20 * 1024 * 1024 + 511;
        let data: Vec<u8> = (0..total).map(|i| ((i * 17 + 3) % 247) as u8).collect();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut stream = BufferedHttpStream::new(
            Arc::new(UnknownLenMemFetcher { data: data.clone() }),
            None,
            cancel,
        )
        .unwrap();

        let mut out = Vec::with_capacity(total);
        let mut chunk = [0u8; 64 * 1024];
        let mut max_buffered = 0usize;
        loop {
            let n = stream.read(&mut chunk).unwrap();
            if n == 0 {
                break;
            }
            out.extend_from_slice(&chunk[..n]);
            max_buffered = max_buffered.max(stream.buffered_bytes());
        }
        assert!(max_buffered <= MAX_BUFFERED_STREAM_BYTES);
        assert_eq!(out, data);

        // Backward seek to start after window eviction must re-fetch accurately.
        assert_eq!(stream.seek(SeekFrom::Start(0)).unwrap(), 0);
        let mut head = [0u8; 1024];
        stream.read_exact(&mut head).unwrap();
        assert_eq!(&head[..], &data[..1024]);
    }

    #[test]
    fn paged_reader_20mib_known_and_unknown_length_respects_cache_budget() {
        let total = 20 * 1024 * 1024 + 777;
        let data: Vec<u8> = (0..total).map(|i| ((i * 13 + 7) % 253) as u8).collect();

        for unknown_len in [false, true] {
            let cancel = Arc::new(AtomicBool::new(false));
            let mut reader: Box<dyn ReadSeekMedia> = if unknown_len {
                Box::new(
                    PagedStreamReader::new(
                        UnknownLenMemFetcher { data: data.clone() },
                        None,
                        cancel,
                    )
                    .unwrap(),
                )
            } else {
                Box::new(
                    PagedStreamReader::new(
                        MemFetcher { data: data.clone() },
                        Some(total as u64),
                        cancel,
                    )
                    .unwrap(),
                )
            };

            let mut out = Vec::with_capacity(total);
            let mut buf = [0u8; 128 * 1024];
            loop {
                let n = reader.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..n]);
                assert!(reader.cached_bytes_count() <= MAX_CACHED_CHUNKS * CHUNK_SIZE);
            }
            assert_eq!(out, data);

            let mid = (10 * 1024 * 1024 + 123) as u64;
            assert_eq!(reader.seek(SeekFrom::Start(mid)).unwrap(), mid);
            let mut slice = [0u8; 256];
            reader.read_exact(&mut slice).unwrap();
            assert_eq!(&slice[..], &data[mid as usize..mid as usize + 256]);
        }
    }

    trait ReadSeekMedia: Read + Seek {
        fn cached_bytes_count(&self) -> usize;
    }

    impl<F: RangeFetcher> ReadSeekMedia for PagedStreamReader<F> {
        fn cached_bytes_count(&self) -> usize {
            self.cached_bytes()
        }
    }

    #[test]
    fn stream_detects_representation_change() {
        let total = CHUNK_SIZE * 3;
        let data = vec![0x33u8; total];

        let cancel1 = Arc::new(AtomicBool::new(false));
        let mut reader =
            PagedStreamReader::new(ChangingLenFetcher { data: data.clone() }, None, cancel1)
                .unwrap();
        reader.seek(SeekFrom::Start(CHUNK_SIZE as u64)).unwrap();
        let mut buf = [0u8; 32];
        assert!(reader.read(&mut buf).is_err());

        let cancel2 = Arc::new(AtomicBool::new(false));
        let mut stream =
            BufferedHttpStream::new(Arc::new(ChangingLenFetcher { data }), None, cancel2).unwrap();
        let mut out = Vec::new();
        assert!(stream.read_to_end(&mut out).is_err());
    }

    #[test]
    fn content_range_parser_adversarial_corpus_never_panics() {
        let bad_headers = [
            "",
            "bytes",
            "items 0-10/20",
            "bytes -1-10/20",
            "bytes 10-5/20",
            "bytes 0-20/20",
            "bytes 0-18446744073709551616/*",
            "bytes 18446744073709551615-18446744073709551615/18446744073709551615",
            "bytes */not_a_number",
            "bytes \0/\0",
        ];
        for h in bad_headers {
            assert!(parse_content_range(h).is_err(), "expected err for {h:?}");
        }
        assert!(parse_content_range("bytes */0").is_ok());
        assert!(parse_content_range("bytes 0-0/1").is_ok());
    }
}
