use anyhow::{anyhow, Context, Result};
use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE, USER_AGENT};
use std::collections::HashMap;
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

fn shared_blocking_client() -> Result<reqwest::blocking::Client> {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let built = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .pool_max_idle_per_host(2)
        .build()?;
    let _ = CLIENT.set(built.clone());
    Ok(CLIENT.get().cloned().unwrap_or(built))
}

pub trait RangeFetcher: Send + Sync {
    fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)>;
}

pub struct HttpRangeFetcher {
    client: reqwest::blocking::Client,
    url: String,
    user_agent: String,
}

impl HttpRangeFetcher {
    pub fn new(url: String, user_agent: String) -> Result<Self> {
        let client = shared_blocking_client()?;
        Ok(Self {
            client,
            url,
            user_agent,
        })
    }
}

impl RangeFetcher for HttpRangeFetcher {
    fn fetch_range(&self, start: u64, end_inclusive: u64) -> Result<(Vec<u8>, Option<u64>)> {
        let range_header = format!("bytes={start}-{end_inclusive}");
        let ua = if self.user_agent.is_empty() {
            "com.google.android.apps.youtube.vr.oculus/1.60.19 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip"
        } else {
            self.user_agent.as_str()
        };
        let resp = self
            .client
            .get(&self.url)
            .header(RANGE, range_header)
            .header(USER_AGENT, ua)
            .send()
            .context("HTTP range request failed")?;

        if resp.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && start > 0 {
            return Ok((Vec::new(), None));
        }
        if !resp.status().is_success() {
            return Err(anyhow!("HTTP range request returned {}", resp.status()));
        }

        let total_len = parse_total_length(
            resp.headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            resp.headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            start,
        );

        let bytes = resp.bytes()?.to_vec();
        Ok((bytes, total_len))
    }
}

fn parse_total_length(
    content_range: Option<&str>,
    content_length: Option<&str>,
    start: u64,
) -> Option<u64> {
    if let Some(cr) = content_range {
        if let Some((_, total_str)) = cr.split_once('/') {
            if let Ok(total) = total_str.trim().parse::<u64>() {
                return Some(total);
            }
        }
    }
    if start == 0 {
        if let Some(cl) = content_length {
            if let Ok(len) = cl.trim().parse::<u64>() {
                return Some(len);
            }
        }
    }
    None
}

struct StreamBufferState {
    data: Vec<u8>,
    read_pos: usize,
    total_len: Option<u64>,
    finished: bool,
    error: Option<String>,
}

/// Sequential HTTP stream with background prefetching into RAM and retries.
/// Eliminates network stalls inside the audio decode loop.
pub struct BufferedHttpStream {
    shared: Arc<(Mutex<StreamBufferState>, Condvar)>,
    pos: usize,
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
        let first_end = (CHUNK_SIZE as u64).saturating_sub(1);
        let (mut first_chunk, detected_len) = fetcher.fetch_range(0, first_end)?;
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
                read_pos: 0,
                total_len,
                finished: already_done,
                error: None,
            }),
            Condvar::new(),
        ));

        if !already_done {
            let shared_bg = shared.clone();
            let cancel_bg = cancel.clone();
            std::thread::Builder::new()
                .name("ytmd-prefetch-thread".into())
                .spawn(move || {
                    prefetch_loop(fetcher, shared_bg, cancel_bg);
                })?;
        }

        Ok(Self {
            shared,
            pos: 0,
            cancel,
        })
    }

    pub fn clone_at_start(&self) -> Self {
        Self {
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
}

fn prefetch_loop<F: RangeFetcher>(
    fetcher: Arc<F>,
    shared: Arc<(Mutex<StreamBufferState>, Condvar)>,
    cancel: Arc<AtomicBool>,
) {
    let (lock, cvar) = &*shared;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let (offset, total_len) = {
            let mut guard = lock.lock().unwrap();
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if guard.finished {
                    return;
                }
                if guard.data.len().saturating_sub(guard.read_pos) < MAX_PREFETCH_AHEAD {
                    break;
                }
                let (new_guard, _) = cvar
                    .wait_timeout(guard, Duration::from_millis(250))
                    .unwrap();
                guard = new_guard;
            }
            (guard.data.len() as u64, guard.total_len)
        };

        if let Some(t) = total_len {
            if offset >= t {
                let mut guard = lock.lock().unwrap();
                guard.finished = true;
                cvar.notify_all();
                break;
            }
        }

        let mut end = offset + PREFETCH_CHUNK_SIZE as u64 - 1;
        if let Some(t) = total_len {
            end = end.min(t - 1);
        }

        let mut fetched: Option<(Vec<u8>, Option<u64>)> = None;
        let mut last_err = None;
        for attempt in 0..3 {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            match fetcher.fetch_range(offset, end) {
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
                    let is_forbidden = msg.contains("403");
                    last_err = Some(msg);
                    if is_forbidden {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        }

        match fetched {
            Some((chunk, detected_len)) => {
                let mut guard = lock.lock().unwrap();
                if guard.total_len.is_none() {
                    guard.total_len = detected_len;
                }
                let chunk_len = chunk.len();
                guard.data.extend_from_slice(&chunk);
                if chunk_len == 0
                    || guard
                        .total_len
                        .map(|t| guard.data.len() as u64 >= t)
                        .unwrap_or(false)
                {
                    guard.finished = true;
                }
                cvar.notify_all();
            }
            None => {
                let mut guard = lock.lock().unwrap();
                guard.error = last_err;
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
            if self.pos < guard.data.len() {
                let avail = &guard.data[self.pos..];
                let n = avail.len().min(buf.len());
                buf[..n].copy_from_slice(&avail[..n]);
                self.pos += n;
                if self.pos > guard.read_pos {
                    guard.read_pos = self.pos;
                    if guard.data.len().saturating_sub(guard.read_pos) < MAX_PREFETCH_AHEAD {
                        cvar.notify_all();
                    }
                }
                return Ok(n);
            }
            if let Some(ref err) = guard.error {
                return Err(io::Error::other(err.clone()));
            }
            if guard.finished {
                return Ok(0);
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
        let mut guard = lock.lock().unwrap();

        let target: i64 = match style {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => {
                let len = guard.total_len.unwrap_or(guard.data.len() as u64) as i64;
                len + delta
            }
        };

        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Seek before start of stream",
            ));
        }

        let target_usize = target as usize;
        if target_usize > guard.read_pos {
            guard.read_pos = target_usize;
            cvar.notify_all();
        }
        while target_usize > guard.data.len() {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Stream cancelled",
                ));
            }
            if let Some(ref err) = guard.error {
                return Err(io::Error::other(err.clone()));
            }
            if guard.finished {
                break;
            }
            let (new_guard, _) = cvar
                .wait_timeout(guard, Duration::from_millis(200))
                .unwrap();
            guard = new_guard;
        }

        let clamped = target_usize.min(guard.data.len());
        self.pos = clamped;
        guard.read_pos = clamped;
        if guard.data.len().saturating_sub(guard.read_pos) < MAX_PREFETCH_AHEAD {
            cvar.notify_all();
        }
        Ok(self.pos as u64)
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
    total_len: u64,
    cache: HashMap<u64, Vec<u8>>,
    lru: Vec<u64>,
}

impl PagedStreamReader<HttpRangeFetcher> {
    pub fn open_url(url: String, user_agent: String, known_len: Option<u64>) -> Result<Self> {
        let fetcher = HttpRangeFetcher::new(url, user_agent)?;
        Self::new(fetcher, known_len)
    }
}

impl<F: RangeFetcher> PagedStreamReader<F> {
    pub fn new(fetcher: F, known_len: Option<u64>) -> Result<Self> {
        let first_end = (CHUNK_SIZE as u64).saturating_sub(1);
        let (first_chunk, detected_len) = fetcher.fetch_range(0, first_end)?;
        let total_len = detected_len
            .or(known_len)
            .unwrap_or(first_chunk.len() as u64);

        let mut cache = HashMap::new();
        cache.insert(0, first_chunk);

        Ok(Self {
            fetcher,
            pos: 0,
            total_len,
            cache,
            lru: vec![0],
        })
    }

    pub fn total_len(&self) -> u64 {
        self.total_len
    }

    fn get_chunk(&mut self, chunk_idx: u64) -> io::Result<&[u8]> {
        if !self.cache.contains_key(&chunk_idx) {
            let start = chunk_idx * CHUNK_SIZE as u64;
            if start >= self.total_len {
                return Ok(&[]);
            }
            let end = (start + CHUNK_SIZE as u64 - 1).min(self.total_len - 1);
            let mut last_err = None;
            let mut data = None;
            for attempt in 0..3 {
                match self.fetcher.fetch_range(start, end) {
                    Ok((bytes, _)) => {
                        data = Some(bytes);
                        break;
                    }
                    Err(e) => {
                        let msg = e.to_string();
                        let is_forbidden = msg.contains("403");
                        last_err = Some(e);
                        if is_forbidden || attempt == 2 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(150));
                    }
                }
            }
            let data = match data {
                Some(bytes) => bytes,
                None => {
                    return Err(io::Error::other(
                        last_err.unwrap_or_else(|| anyhow!("HTTP range request failed")),
                    ));
                }
            };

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
        if self.pos >= self.total_len || buf.is_empty() {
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
        let new_pos: i64 = match style {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(delta) => self.pos as i64 + delta,
            SeekFrom::End(delta) => self.total_len as i64 + delta,
        };
        if new_pos < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Seek before start of stream",
            ));
        }
        self.pos = (new_pos as u64).min(self.total_len);
        Ok(self.pos)
    }
}

impl<F: RangeFetcher> MediaSource for PagedStreamReader<F> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.total_len)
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
        let mut reader = PagedStreamReader::new(MemFetcher { data: data.clone() }, None).unwrap();

        assert!(reader.is_seekable());
        assert_eq!(reader.byte_len(), Some(total as u64));
        assert_eq!(reader.total_len(), total as u64);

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
}
