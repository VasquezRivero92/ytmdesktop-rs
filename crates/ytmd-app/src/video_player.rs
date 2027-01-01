use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ytmd_audio::stream_source::{HttpRangeFetcher, RangeFetcher};

pub const VIDEO_W: usize = 854;
pub const VIDEO_H: usize = 480;
const VIDEO_FPS: f64 = 30.0;
const FRAME_BYTES: usize = VIDEO_W * VIDEO_H * 3;
const INITIAL_PROBE_BYTES: u64 = 256 * 1024;
const PROXY_CHUNK_BYTES: u64 = 1024 * 1024;
const MAX_PROXY_CONNECTIONS: usize = 8;
const MAX_PROXY_HEADERS: usize = 32;
const MAX_PROXY_HEADER_LINE_BYTES: usize = 4096;
const MAX_PROXY_TOTAL_HEADER_BYTES: usize = 32 * 1024;
const PROXY_HEADER_DEADLINE: Duration = Duration::from_secs(5);

/// Parse an HTTP `Range: bytes=...` header value against `total_len`.
/// Returns `Some((start, end_inclusive))` if satisfiable, or `None` if invalid/unsatisfiable.
fn parse_range_header(value: &str, total_len: u64) -> Option<(u64, u64)> {
    if total_len == 0 {
        return None;
    }
    let spec = value.trim().strip_prefix("bytes=")?;
    // Only handle the first range if multiple are listed.
    let first = spec.split(',').next()?.trim();
    let (start_str, end_str) = first.split_once('-')?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix range: bytes=-N
        let suffix: u64 = end_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_len.saturating_sub(suffix);
        return Some((start, total_len - 1));
    }

    let start: u64 = start_str.parse().ok()?;
    if start >= total_len {
        return None;
    }
    let end = if end_str.is_empty() {
        total_len - 1
    } else {
        let parsed_end: u64 = end_str.parse().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end.min(total_len - 1)
    };
    Some((start, end))
}

struct ProxyConnGuard(Arc<AtomicUsize>);

impl Drop for ProxyConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct RangeProxy {
    local_url: String,
    stop: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
    listener_handle: Option<std::thread::JoinHandle<()>>,
    worker_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

impl RangeProxy {
    /// Start a local loopback HTTP server that translates FFmpeg's open-ended
    /// HTTP requests into bounded `Range: bytes=start-end` requests against YouTube.
    /// YouTube throttles open-ended video requests to ~65-120 KB/s (or returns 403),
    /// whereas bounded Range requests transfer at full speed (~20 MB/s).
    fn start(
        url: String,
        user_agent: String,
        parent_stop: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let fetcher = Arc::new(
            HttpRangeFetcher::new(url, user_agent)
                .map_err(|e| format!("No se pudo iniciar cliente HTTP de video: {e}"))?,
        );
        Self::start_with_fetcher(fetcher, parent_stop)
    }

    fn start_with_fetcher<F: RangeFetcher + 'static>(
        fetcher: Arc<F>,
        parent_stop: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let (first_chunk, total_len) = fetcher
            .fetch_until(0, INITIAL_PROBE_BYTES - 1, &|| {
                parent_stop.load(Ordering::Acquire)
            })
            .map_err(|e| format!("No se pudo leer el flujo de video: {e}"))?;
        if first_chunk.is_empty() {
            return Err("El servidor devolvió un flujo de video vacío".to_string());
        }
        let first_chunk = Arc::new(first_chunk);

        let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
            .map_err(|e| format!("No se pudo abrir proxy local de video: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("No se pudo leer puerto local de video: {e}"))?
            .port();
        let _ = listener.set_nonblocking(true);

        let proxy_stop = Arc::new(AtomicBool::new(false));
        let stop_loop = proxy_stop.clone();
        let active_conns = Arc::new(AtomicUsize::new(0));
        let active_loop = active_conns.clone();
        let worker_handles: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let workers_loop = worker_handles.clone();

        let listener_handle = std::thread::Builder::new()
            .name("ytmd-video-proxy".into())
            .spawn(move || {
                while !stop_loop.load(Ordering::Relaxed) && !parent_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let prev = active_loop.fetch_add(1, Ordering::AcqRel);
                            if prev >= MAX_PROXY_CONNECTIONS {
                                active_loop.fetch_sub(1, Ordering::AcqRel);
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.write_all(
                                    b"HTTP/1.1 503 Service Unavailable\r\nConnection: close\r\n\r\n",
                                );
                                continue;
                            }
                            let f = fetcher.clone();
                            let fc = first_chunk.clone();
                            let s1 = stop_loop.clone();
                            let s2 = parent_stop.clone();
                            let guard = ProxyConnGuard(active_loop.clone());
                            if let Ok(handle) = std::thread::Builder::new()
                                .name("ytmd-video-proxy-conn".into())
                                .spawn(move || {
                                    let _guard = guard;
                                    handle_proxy_conn(stream, f, fc, total_len, s1, s2);
                                })
                            {
                                if let Ok(mut list) = workers_loop.lock() {
                                    list.retain(|h| !h.is_finished());
                                    list.push(handle);
                                }
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| format!("No se pudo iniciar hilo proxy de video: {e}"))?;

        Ok(Self {
            local_url: format!("http://127.0.0.1:{port}/video"),
            stop: proxy_stop,
            active_conns,
            listener_handle: Some(listener_handle),
            worker_handles,
        })
    }

    #[cfg(test)]
    fn active_connections(&self) -> usize {
        self.active_conns.load(Ordering::Acquire)
    }
}

impl Drop for RangeProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.listener_handle.take() {
            let _ = handle.join();
        }
        let handles = if let Ok(mut list) = self.worker_handles.lock() {
            std::mem::take(&mut *list)
        } else {
            Vec::new()
        };
        for handle in handles {
            let _ = handle.join();
        }
        let _ = &self.active_conns;
    }
}

enum BoundedLine {
    Ok(String),
    Eof,
    TooLarge,
    TimedOut,
}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
    deadline: Instant,
    proxy_stop: &AtomicBool,
    parent_stop: &AtomicBool,
) -> BoundedLine {
    let mut buf = Vec::with_capacity(max_bytes.min(512));
    loop {
        if proxy_stop.load(Ordering::Relaxed)
            || parent_stop.load(Ordering::Relaxed)
            || Instant::now() >= deadline
        {
            return BoundedLine::TimedOut;
        }
        match reader.fill_buf() {
            Ok([]) => {
                if buf.is_empty() {
                    return BoundedLine::Eof;
                }
                return BoundedLine::Ok(String::from_utf8_lossy(&buf).into_owned());
            }
            Ok(avail) => {
                if let Some(nl_pos) = avail.iter().position(|&b| b == b'\n') {
                    let take = nl_pos + 1;
                    if buf.len() + take > max_bytes {
                        reader.consume(take);
                        return BoundedLine::TooLarge;
                    }
                    buf.extend_from_slice(&avail[..take]);
                    reader.consume(take);
                    return BoundedLine::Ok(String::from_utf8_lossy(&buf).into_owned());
                }
                let avail_len = avail.len();
                if buf.len() + avail_len > max_bytes {
                    reader.consume(avail_len);
                    return BoundedLine::TooLarge;
                }
                buf.extend_from_slice(avail);
                reader.consume(avail_len);
            }
            Err(ref e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => return BoundedLine::Eof,
        }
    }
}

// Keep the existing stall budget, but poll teardown between short writes.
fn write_video_bytes(mut bytes: &[u8], stream: &mut TcpStream, stopped: impl Fn() -> bool) -> bool {
    let mut progress = Instant::now();
    while !bytes.is_empty() {
        if stopped() || progress.elapsed() >= Duration::from_secs(10) {
            return false;
        }
        match stream.write(bytes) {
            Ok(0) => return false,
            Ok(n) => {
                bytes = &bytes[n..];
                progress = Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => return false,
        }
    }
    true
}

fn handle_proxy_conn<F: RangeFetcher>(
    mut stream: TcpStream,
    fetcher: Arc<F>,
    first_chunk: Arc<Vec<u8>>,
    total_len: Option<u64>,
    proxy_stop: Arc<AtomicBool>,
    parent_stop: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));

    let mut method = String::new();
    let mut path = String::new();
    let mut range_header: Option<String> = None;
    let mut header_too_large = false;
    let mut header_timed_out = false;
    let deadline = Instant::now() + PROXY_HEADER_DEADLINE;

    {
        let mut reader = BufReader::new(&stream);
        let first_line = match read_bounded_line(
            &mut reader,
            MAX_PROXY_HEADER_LINE_BYTES,
            deadline,
            &proxy_stop,
            &parent_stop,
        ) {
            BoundedLine::Ok(line) if !line.trim().is_empty() => line,
            BoundedLine::TooLarge => {
                header_too_large = true;
                String::new()
            }
            BoundedLine::TimedOut => {
                header_timed_out = true;
                String::new()
            }
            BoundedLine::Ok(_) | BoundedLine::Eof => return,
        };

        if !header_too_large && !header_timed_out {
            let mut total_header_bytes = first_line.len();
            let mut parts = first_line.split_whitespace();
            if let Some(m) = parts.next() {
                method = m.to_ascii_uppercase();
            }
            if let Some(p) = parts.next() {
                path = p.to_string();
            }
            let mut header_count = 0usize;
            loop {
                match read_bounded_line(
                    &mut reader,
                    MAX_PROXY_HEADER_LINE_BYTES,
                    deadline,
                    &proxy_stop,
                    &parent_stop,
                ) {
                    BoundedLine::Eof => break,
                    BoundedLine::TooLarge => {
                        header_too_large = true;
                        break;
                    }
                    BoundedLine::TimedOut => {
                        header_timed_out = true;
                        break;
                    }
                    BoundedLine::Ok(line) => {
                        total_header_bytes = total_header_bytes.saturating_add(line.len());
                        if total_header_bytes > MAX_PROXY_TOTAL_HEADER_BYTES {
                            header_too_large = true;
                            break;
                        }
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            break;
                        }
                        header_count += 1;
                        if header_count > MAX_PROXY_HEADERS {
                            header_too_large = true;
                            break;
                        }
                        if let Some((name, val)) = trimmed.split_once(':') {
                            if name.trim().eq_ignore_ascii_case("range") {
                                range_header = Some(val.trim().to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    if header_timed_out {
        let _ = stream.write_all(b"HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n");
        return;
    }

    if header_too_large {
        let _ = stream.write_all(
            b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\n\r\n",
        );
        return;
    }

    if method != "GET" && method != "HEAD" {
        let _ = stream.write_all(b"HTTP/1.1 405 Method Not Allowed\r\nConnection: close\r\n\r\n");
        return;
    }

    if path != "/video" {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
        return;
    }

    let (start, end_opt, status_line) = if let Some(total) = total_len {
        if let Some(ref rh) = range_header {
            match parse_range_header(rh, total) {
                Some((s, e)) => (s, Some(e), "HTTP/1.1 206 Partial Content"),
                None => {
                    let resp = format!(
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nConnection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
            }
        } else {
            (0, Some(total.saturating_sub(1)), "HTTP/1.1 200 OK")
        }
    } else {
        (0, None, "HTTP/1.1 200 OK")
    };

    let mut headers =
        format!("{status_line}\r\nAccept-Ranges: bytes\r\nContent-Type: video/mp4\r\n");
    if let (Some(total), Some(end)) = (total_len, end_opt) {
        let content_len = end.saturating_sub(start) + 1;
        headers.push_str(&format!("Content-Length: {content_len}\r\n"));
        if status_line.contains("206") {
            headers.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
        }
    }
    headers.push_str("Connection: close\r\n\r\n");

    if stream.write_all(headers.as_bytes()).is_err() {
        return;
    }
    if method == "HEAD" {
        return;
    }

    let stopped = || proxy_stop.load(Ordering::Acquire) || parent_stop.load(Ordering::Acquire);
    let mut pos = start;
    let cached_len = first_chunk.len() as u64;

    loop {
        if proxy_stop.load(Ordering::Relaxed) || parent_stop.load(Ordering::Relaxed) {
            break;
        }
        if let Some(end) = end_opt {
            if pos > end {
                break;
            }
        }

        // Serve from cached initial chunk when within its range (instant moov/header reads)
        if pos < cached_len {
            let avail_end = end_opt
                .map(|e| e.min(cached_len - 1))
                .unwrap_or(cached_len - 1);
            let slice = &first_chunk[pos as usize..=avail_end as usize];
            if !write_video_bytes(slice, &mut stream, stopped) {
                break;
            }
            pos = avail_end + 1;
            continue;
        }

        let chunk_end = match end_opt {
            Some(end) => (pos + PROXY_CHUNK_BYTES - 1).min(end),
            None => pos + PROXY_CHUNK_BYTES - 1,
        };

        let mut fetched: Option<Vec<u8>> = None;
        for attempt in 0..3 {
            if proxy_stop.load(Ordering::Relaxed) || parent_stop.load(Ordering::Relaxed) {
                return;
            }
            match fetcher.fetch_until(pos, chunk_end, &|| {
                proxy_stop.load(Ordering::Acquire) || parent_stop.load(Ordering::Acquire)
            }) {
                Ok((bytes, observed_total)) => {
                    if matches!((total_len, observed_total), (Some(a), Some(b)) if a != b)
                        || bytes.len() as u64 > chunk_end - pos + 1
                    {
                        return;
                    }
                    fetched = Some(bytes);
                    break;
                }
                Err(_) if stopped() => return,
                Err(_) if attempt < 2 => {
                    std::thread::sleep(Duration::from_millis(150 * (attempt as u64 + 1)));
                }
                Err(_) => break,
            }
        }

        let Some(bytes) = fetched else {
            break;
        };
        if bytes.is_empty() {
            break;
        }
        if !write_video_bytes(&bytes, &mut stream, stopped) {
            break;
        }
        pos += bytes.len() as u64;
    }
}

#[derive(Debug, Clone)]
struct SyncClock {
    anchor_secs: f64,
    anchor_time: Instant,
    playing: bool,
    speed: f64,
}

impl SyncClock {
    fn new(start_secs: f64, playing: bool, speed: f64) -> Self {
        Self {
            anchor_secs: start_secs.max(0.0),
            anchor_time: Instant::now(),
            playing,
            speed: speed.clamp(0.5, 2.0),
        }
    }

    fn current_secs(&self) -> f64 {
        if self.playing {
            self.anchor_secs + self.anchor_time.elapsed().as_secs_f64() * self.speed
        } else {
            self.anchor_secs
        }
    }
}

pub struct VideoPlayer {
    active_video_id: Option<String>,
    stream_source: Option<(String, String)>,
    texture: Option<TextureHandle>,
    frame_rx: Option<Receiver<(f64, Vec<u8>)>>,
    recycle_tx: Option<SyncSender<Vec<u8>>>,
    stop_flag: Option<Arc<AtomicBool>>,
    ended: Arc<AtomicBool>,
    clock: Arc<Mutex<SyncClock>>,
    last_audio_pos: f64,
    last_playing: bool,
    last_speed: f64,
    last_frame_pts: f64,
    ffmpeg_missing: Arc<AtomicBool>,
    ffmpeg_error: Arc<Mutex<Option<String>>>,
    loading_started: Option<Instant>,
    loading: bool,
    error: Option<String>,
}

impl Default for VideoPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoPlayer {
    pub fn new() -> Self {
        Self {
            active_video_id: None,
            stream_source: None,
            texture: None,
            frame_rx: None,
            recycle_tx: None,
            stop_flag: None,
            ended: Arc::new(AtomicBool::new(false)),
            clock: Arc::new(Mutex::new(SyncClock::new(0.0, false, 1.0))),
            last_audio_pos: 0.0,
            last_playing: false,
            last_speed: 1.0,
            last_frame_pts: 0.0,
            ffmpeg_missing: Arc::new(AtomicBool::new(false)),
            ffmpeg_error: Arc::new(Mutex::new(None)),
            loading_started: None,
            loading: false,
            error: None,
        }
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn set_loading(&mut self, loading: bool) {
        self.loading = loading;
        self.loading_started = if loading { Some(Instant::now()) } else { None };
    }

    pub fn set_error(&mut self, err: Option<String>) {
        self.loading = false;
        self.loading_started = None;
        self.error = err;
    }

    pub fn stop(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::SeqCst);
        }
        // Detach shared status atomics so an exiting previous decode thread
        // cannot poison a newly-loading next track.
        self.ended = Arc::new(AtomicBool::new(false));
        self.ffmpeg_missing = Arc::new(AtomicBool::new(false));
        self.ffmpeg_error = Arc::new(Mutex::new(None));
        self.frame_rx = None;
        self.recycle_tx = None;
        self.texture = None;
        self.active_video_id = None;
        self.stream_source = None;
        self.last_frame_pts = 0.0;
        self.loading_started = None;
        self.loading = false;
        self.error = None;
    }

    pub fn start_stream(
        &mut self,
        ctx: Context,
        video_id: String,
        url: String,
        user_agent: String,
        start_secs: f64,
    ) {
        self.stop();

        let start = start_secs.max(0.0);
        self.active_video_id = Some(video_id);
        self.stream_source = Some((url.clone(), user_agent.clone()));
        self.last_frame_pts = start;
        self.last_audio_pos = start;
        self.loading = true;
        self.loading_started = Some(Instant::now());
        self.error = None;
        if let Ok(mut clk) = self.clock.lock() {
            *clk = SyncClock::new(start, self.last_playing, self.last_speed);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let ended = Arc::new(AtomicBool::new(false));
        let ffmpeg_missing = Arc::new(AtomicBool::new(false));
        let ffmpeg_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = sync_channel::<(f64, Vec<u8>)>(2);
        let (recycle_tx, recycle_rx) = sync_channel::<Vec<u8>>(3);
        for _ in 0..3 {
            let _ = recycle_tx.try_send(vec![0u8; FRAME_BYTES]);
        }
        self.stop_flag = Some(stop.clone());
        self.ended = ended.clone();
        self.ffmpeg_missing = ffmpeg_missing.clone();
        self.ffmpeg_error = ffmpeg_error.clone();
        self.frame_rx = Some(rx);
        self.recycle_tx = Some(recycle_tx);

        let clock = self.clock.clone();

        let spawn_res = std::thread::Builder::new()
            .name("ytmd-video-decode".into())
            .spawn(move || {
                let proxy = match RangeProxy::start(url, user_agent, stop.clone()) {
                    Ok(p) => p,
                    Err(msg) => {
                        tracing::warn!(error = %msg, "Video range proxy failed to start");
                        if let Ok(mut slot) = ffmpeg_error.lock() {
                            *slot = Some(msg);
                        }
                        ended.store(true, Ordering::SeqCst);
                        ctx.request_repaint();
                        return;
                    }
                };

                let mut cmd = Command::new("ffmpeg");
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    cmd.creation_flags(CREATE_NO_WINDOW);
                }

                let mut args: Vec<String> = vec![
                    "-hide_banner".into(),
                    "-loglevel".into(),
                    "error".into(),
                    "-threads".into(),
                    "2".into(),
                    "-rw_timeout".into(),
                    "10000000".into(),
                ];
                if start > 0.5 {
                    args.push("-ss".into());
                    args.push(format!("{start:.2}"));
                }
                args.extend([
                    "-i".into(),
                    proxy.local_url.clone(),
                    "-an".into(),
                    "-sn".into(),
                    "-dn".into(),
                    "-vf".into(),
                    "scale=854:480:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad=854:480:(ow-iw)/2:(oh-ih)/2:black,fps=30".into(),
                    "-f".into(),
                    "rawvideo".into(),
                    "-pix_fmt".into(),
                    "rgb24".into(),
                    "-".into(),
                ]);

                cmd.args(&args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());

                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        if e.kind() == std::io::ErrorKind::NotFound {
                            ffmpeg_missing.store(true, Ordering::SeqCst);
                        }
                        ended.store(true, Ordering::SeqCst);
                        ctx.request_repaint();
                        return;
                    }
                };
                if let Some(mut stderr) = child.stderr.take() {
                    let err_slot = ffmpeg_error.clone();
                    let _ = std::thread::Builder::new()
                        .name("ytmd-video-stderr".into())
                        .spawn(move || {
                            let mut buf = Vec::new();
                            let _ = stderr.by_ref().take(2048).read_to_end(&mut buf);
                            let text = String::from_utf8_lossy(&buf).trim().to_string();
                            if !text.is_empty() {
                                let last_line = text
                                    .lines()
                                    .rev()
                                    .find(|l| !l.trim().is_empty())
                                    .unwrap_or(&text)
                                    .trim()
                                    .to_string();
                                tracing::warn!(stderr = %last_line, "FFmpeg video decode error");
                                if let Ok(mut slot) = err_slot.lock() {
                                    *slot = Some(last_line);
                                }
                            }
                        });
                }
                let Some(mut stdout) = child.stdout.take() else {
                    let _ = child.kill();
                    let _ = child.wait();
                    ended.store(true, Ordering::SeqCst);
                    ctx.request_repaint();
                    return;
                };

                let mut frame_idx: u64 = 0;
                let mut spare_buf: Option<Vec<u8>> = None;
                loop {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }

                    let mut buf = spare_buf
                        .take()
                        .or_else(|| recycle_rx.try_recv().ok())
                        .unwrap_or_else(|| vec![0u8; FRAME_BYTES]);
                    if buf.len() != FRAME_BYTES {
                        buf.resize(FRAME_BYTES, 0);
                    }
                    let mut read_total = 0usize;
                    let mut eof = false;
                    while read_total < FRAME_BYTES {
                        if stop.load(Ordering::Relaxed) {
                            eof = true;
                            break;
                        }
                        match stdout.read(&mut buf[read_total..]) {
                            Ok(0) => {
                                eof = true;
                                break;
                            }
                            Ok(n) => read_total += n,
                            Err(_) => {
                                eof = true;
                                break;
                            }
                        }
                    }
                    if eof {
                        break;
                    }

                    let pts = start + (frame_idx as f64) / VIDEO_FPS;
                    frame_idx += 1;

                    // Pace smoothly against wall-clock interpolated audio position
                    if frame_idx > 1 {
                        loop {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            let (playing, now_secs) = clock
                                .lock()
                                .map(|c| (c.playing, c.current_secs()))
                                .unwrap_or((false, pts));
                            let diff = pts - now_secs;
                            if diff <= 0.012 {
                                break;
                            }
                            let sleep_ms = if !playing {
                                40
                            } else {
                                (diff * 1000.0).clamp(2.0, 30.0) as u64
                            };
                            std::thread::sleep(Duration::from_millis(sleep_ms));
                        }
                    }

                    if stop.load(Ordering::Relaxed) {
                        break;
                    }

                    let now_secs = clock
                        .lock()
                        .map(|c| c.current_secs())
                        .unwrap_or(pts);
                    if frame_idx > 2 && pts + 0.25 < now_secs {
                        // Drop late frame and keep buffer for immediate reuse
                        spare_buf = Some(buf);
                        continue;
                    }

                    match tx.try_send((pts, buf)) {
                        Ok(()) => {
                            ctx.request_repaint();
                        }
                        Err(TrySendError::Full((_, returned))) => {
                            spare_buf = Some(returned);
                        }
                        Err(TrySendError::Disconnected(_)) => break,
                    }
                }

                let _ = child.kill();
                let _ = child.wait();
                ended.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            });
        if spawn_res.is_err() {
            self.ended.store(true, Ordering::SeqCst);
        }
    }

    pub fn sync_and_poll(&mut self, ctx: &Context, audio_pos: f64, playing: bool, speed: f32) {
        let speed_f64 = (speed as f64).clamp(0.5, 2.0);
        let pos_changed = (audio_pos - self.last_audio_pos).abs() > 0.01;
        let play_changed = playing != self.last_playing;
        let speed_changed = (speed_f64 - self.last_speed).abs() > 0.01;

        if pos_changed || play_changed || speed_changed {
            self.last_audio_pos = audio_pos;
            self.last_playing = playing;
            self.last_speed = speed_f64;
            if let Ok(mut clk) = self.clock.lock() {
                let current_interp = clk.current_secs();
                if (audio_pos - current_interp).abs() > 0.35 || play_changed || speed_changed {
                    *clk = SyncClock::new(audio_pos, playing, speed_f64);
                } else {
                    clk.playing = playing;
                    clk.speed = speed_f64;
                }
            }
        }

        if let (Some(vid), Some((url, ua))) =
            (self.active_video_id.clone(), self.stream_source.clone())
        {
            if !self.loading && (audio_pos - self.last_frame_pts).abs() > 2.5 {
                self.start_stream(ctx.clone(), vid, url, ua, audio_pos);
            }
        }

        let mut newest: Option<(f64, Vec<u8>)> = None;
        if let Some(ref rx) = self.frame_rx {
            while let Ok(frame) = rx.try_recv() {
                if let Some((_, old_buf)) = newest.replace(frame) {
                    if let Some(ref rtx) = self.recycle_tx {
                        let _ = rtx.try_send(old_buf);
                    }
                }
            }
        }

        if let Some((pts, rgb)) = newest {
            self.last_frame_pts = pts;
            self.loading = false;
            self.loading_started = None;
            self.error = None;
            let image = ColorImage::from_rgb([VIDEO_W, VIDEO_H], &rgb);
            if let Some(ref mut tex) = self.texture {
                tex.set(image, TextureOptions::LINEAR);
            } else {
                self.texture =
                    Some(ctx.load_texture("ytmd_watch_video", image, TextureOptions::LINEAR));
            }
            if let Some(ref rtx) = self.recycle_tx {
                let _ = rtx.try_send(rgb);
            }
        } else if self.loading && self.ended.load(Ordering::Relaxed) && self.texture.is_none() {
            self.loading = false;
            self.loading_started = None;
            let detail = self.ffmpeg_error.lock().ok().and_then(|g| g.clone());
            self.error = Some(if self.ffmpeg_missing.load(Ordering::Relaxed) {
                "FFmpeg no está instalado o no está en el PATH (requerido para reproducir video)"
                    .to_string()
            } else if let Some(msg) = detail {
                format!("No se pudo reproducir el video ({msg})")
            } else {
                "No se pudo iniciar la decodificación de video".to_string()
            });
        } else if self.loading
            && self.texture.is_none()
            && self
                .loading_started
                .is_some_and(|t| t.elapsed() > Duration::from_secs(15))
        {
            if let Some(flag) = self.stop_flag.take() {
                flag.store(true, Ordering::SeqCst);
            }
            self.frame_rx = None;
            self.recycle_tx = None;
            self.loading = false;
            self.loading_started = None;
            self.error =
                Some("Tiempo de espera agotado al cargar el video para esta pista".to_string());
        }
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    struct MockFetcher {
        data: Vec<u8>,
    }

    impl RangeFetcher for MockFetcher {
        fn fetch_range(
            &self,
            start: u64,
            end_inclusive: u64,
        ) -> anyhow::Result<(Vec<u8>, Option<u64>)> {
            let total = self.data.len() as u64;
            if start >= total {
                return Ok((Vec::new(), Some(total)));
            }
            let end = end_inclusive.min(total - 1);
            Ok((
                self.data[start as usize..=end as usize].to_vec(),
                Some(total),
            ))
        }
    }

    #[test]
    fn parses_http_range_headers() {
        assert_eq!(parse_range_header("bytes=0-", 1000), Some((0, 999)));
        assert_eq!(parse_range_header("bytes=100-199", 1000), Some((100, 199)));
        assert_eq!(parse_range_header("bytes=500-5000", 1000), Some((500, 999)));
        assert_eq!(parse_range_header("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(parse_range_header("bytes=1000-", 1000), None);
        assert_eq!(parse_range_header("bytes=500-100", 1000), None);
    }

    #[test]
    fn range_proxy_serves_open_ended_and_bounded_requests() {
        let payload: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
        let fetcher = Arc::new(MockFetcher {
            data: payload.clone(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let proxy = RangeProxy::start_with_fetcher(fetcher, stop.clone()).unwrap();
        let addr = proxy
            .local_url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/video")
            .unwrap();

        // Open-ended Range request starting past the cached initial chunk
        let mut conn = TcpStream::connect(addr).unwrap();
        conn.write_all(b"GET /video HTTP/1.1\r\nHost: 127.0.0.1\r\nRange: bytes=300000-\r\n\r\n")
            .unwrap();
        let mut resp = Vec::new();
        conn.read_to_end(&mut resp).unwrap();

        let header_end = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP header terminator");
        let headers = String::from_utf8_lossy(&resp[..header_end]);
        assert!(
            headers.starts_with("HTTP/1.1 206 Partial Content"),
            "{headers}"
        );
        assert!(
            headers.contains("Content-Range: bytes 300000-599999/600000"),
            "{headers}"
        );
        assert_eq!(&resp[header_end + 4..], &payload[300_000..]);

        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn range_proxy_rejects_invalid_path_method_and_excessive_headers() {
        let payload = vec![0xAAu8; 300_000];
        let fetcher = Arc::new(MockFetcher { data: payload });
        let stop = Arc::new(AtomicBool::new(false));
        let proxy = RangeProxy::start_with_fetcher(fetcher, stop.clone()).unwrap();
        let addr = proxy
            .local_url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/video")
            .unwrap();

        let send_raw = |req: &str| -> String {
            let mut conn = TcpStream::connect(addr).unwrap();
            conn.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            let _ = conn.read_to_string(&mut resp);
            resp
        };

        assert!(
            send_raw("POST /video HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").starts_with("HTTP/1.1 405")
        );
        assert!(
            send_raw("GET /other HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").starts_with("HTTP/1.1 404")
        );

        let mut many_headers = String::from("GET /video HTTP/1.1\r\n");
        for i in 0..=MAX_PROXY_HEADERS {
            many_headers.push_str(&format!("X-H-{i}: v\r\n"));
        }
        many_headers.push_str("\r\n");
        assert!(send_raw(&many_headers).starts_with("HTTP/1.1 431"));

        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn range_proxy_enforces_max_concurrent_connections_and_cleans_up() {
        let payload = vec![0x55u8; 300_000];
        let fetcher = Arc::new(MockFetcher { data: payload });
        let stop = Arc::new(AtomicBool::new(false));
        let proxy = RangeProxy::start_with_fetcher(fetcher, stop.clone()).unwrap();
        let addr = proxy
            .local_url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/video")
            .unwrap();

        // Open MAX_PROXY_CONNECTIONS idle sockets (no request sent yet, held open up to read timeout).
        let mut held = Vec::new();
        for _ in 0..MAX_PROXY_CONNECTIONS {
            held.push(TcpStream::connect(addr).unwrap());
        }
        let wait_start = Instant::now();
        while proxy.active_connections() < MAX_PROXY_CONNECTIONS
            && wait_start.elapsed() < Duration::from_secs(1)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(proxy.active_connections(), MAX_PROXY_CONNECTIONS);

        // Next connection must be rejected immediately with 503.
        let mut overflow = TcpStream::connect(addr).unwrap();
        let mut resp = String::new();
        let _ = overflow.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 503"), "{resp}");

        drop(held);
        let cleanup_start = Instant::now();
        while proxy.active_connections() > 0 && cleanup_start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(proxy.active_connections(), 0);
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn range_proxy_rejects_unterminated_oversized_line_before_allocation() {
        let payload = vec![0x33u8; 300_000];
        let fetcher = Arc::new(MockFetcher { data: payload });
        let stop = Arc::new(AtomicBool::new(false));
        let proxy = RangeProxy::start_with_fetcher(fetcher, stop.clone()).unwrap();
        let addr = proxy
            .local_url
            .strip_prefix("http://")
            .unwrap()
            .strip_suffix("/video")
            .unwrap();

        let mut sock = TcpStream::connect(addr).unwrap();
        let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
        let oversized = vec![b'A'; 64 * 1024];
        let _ = sock.write_all(&oversized);
        let mut resp = String::new();
        let _ = sock.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 431"), "{resp}");
        stop.store(true, Ordering::SeqCst);
    }

    #[test]
    fn range_proxy_drop_cancels_stalled_origin_headers_and_body() {
        for send_headers in [false, true] {
            let origin = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/data", origin.local_addr().unwrap());
            let (ready, waiting) = sync_channel(1);
            let (release, hold) = sync_channel(1);
            let server = std::thread::spawn(move || {
                for probe in [true, false] {
                    let (mut socket, _) = origin.accept().unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let mut request = BufReader::new(&socket);
                    let mut line = String::new();
                    loop {
                        line.clear();
                        assert!(request.read_line(&mut line).unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                    }
                    if probe {
                        socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-262143/524288\r\nContent-Length: 262144\r\nConnection: close\r\n\r\n").unwrap();
                        socket
                            .write_all(&vec![0; INITIAL_PROBE_BYTES as usize])
                            .unwrap();
                    } else {
                        if send_headers {
                            socket.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 262144-524287/524288\r\nContent-Length: 262144\r\nConnection: close\r\n\r\nx").unwrap();
                        }
                        ready.send(()).unwrap();
                        let _ = hold.recv_timeout(Duration::from_secs(5));
                    }
                }
            });
            let proxy =
                RangeProxy::start(url, String::new(), Arc::new(AtomicBool::new(false))).unwrap();
            let active = proxy.active_conns.clone();
            let addr = proxy
                .local_url
                .strip_prefix("http://")
                .unwrap()
                .strip_suffix("/video")
                .unwrap();
            let mut socket = TcpStream::connect(addr).unwrap();
            socket
                .write_all(
                    b"GET /video HTTP/1.1\r\nHost: localhost\r\nRange: bytes=262144-\r\n\r\n",
                )
                .unwrap();
            waiting.recv_timeout(Duration::from_secs(3)).unwrap();
            let start = Instant::now();
            drop(proxy);
            let elapsed = start.elapsed();
            let _ = release.send(());
            server.join().unwrap();
            assert_eq!(active.load(Ordering::Acquire), 0);
            assert!(
                elapsed < Duration::from_secs(1),
                "proxy shutdown took {elapsed:?}"
            );
        }
    }

    #[test]
    fn range_proxy_100_rapid_start_drop_cycles_leave_zero_orphan_workers() {
        let payload = vec![0x44u8; 300_000];
        let fetcher = Arc::new(MockFetcher { data: payload });
        let stop = Arc::new(AtomicBool::new(false));
        for _ in 0..100 {
            let proxy = RangeProxy::start_with_fetcher(fetcher.clone(), stop.clone()).unwrap();
            let addr = proxy
                .local_url
                .strip_prefix("http://")
                .unwrap()
                .strip_suffix("/video")
                .unwrap()
                .to_string();
            let mut sock = TcpStream::connect(&addr).unwrap();
            sock.write_all(b"HEAD /video HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
                .unwrap();
            let mut resp = String::new();
            let _ = sock.read_to_string(&mut resp);
            assert!(resp.starts_with("HTTP/1.1 200"));
            drop(proxy);
        }
    }

    #[test]
    #[ignore = "Requires FFmpeg on PATH, uses only generated local frames"]
    fn ffmpeg_100_offline_seek_decode_and_proxy_teardown_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("seek.mp4");
        let fixture = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=30:duration=4",
                "-an",
                "-c:v",
                "mpeg4",
                "-q:v",
                "2",
                "-g",
                "15",
                "-movflags",
                "+faststart",
            ])
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            fixture.status.success(),
            "{}",
            String::from_utf8_lossy(&fixture.stderr)
        );
        let data = std::fs::read(path).unwrap();
        assert!(data.len() > INITIAL_PROBE_BYTES as usize);
        let fetcher = Arc::new(MockFetcher { data });
        let mut previous = Vec::new();
        for cycle in 0..100 {
            let stop = Arc::new(AtomicBool::new(false));
            let proxy = RangeProxy::start_with_fetcher(fetcher.clone(), stop.clone()).unwrap();
            let active = proxy.active_conns.clone();
            let pos = if cycle % 2 == 0 { "0.5" } else { "3.0" };
            let output = Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-xerror",
                    "-rw_timeout",
                    "3000000",
                    "-ss",
                    pos,
                    "-i",
                    &proxy.local_url,
                    "-an",
                    "-frames:v",
                    "2",
                    "-pix_fmt",
                    "rgb24",
                    "-f",
                    "rawvideo",
                    "-",
                ])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "cycle {cycle}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(output.stdout.len(), 2 * 320 * 180 * 3);
            assert_ne!(
                output.stdout, previous,
                "seek did not change the frame at cycle {cycle}"
            );
            previous = output.stdout;
            stop.store(true, Ordering::Release);
            drop(proxy);
            assert_eq!(active.load(Ordering::Acquire), 0);
            assert_eq!(Arc::strong_count(&fetcher), 1);
        }
    }

    #[test]
    #[ignore = "Requires live internet access to YouTube and FFmpeg"]
    fn live_music_video_decodes_quickly_via_range_proxy() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = ytmd_innertube::InnerTubeClient::new(None).unwrap();
        for vid in ["dX4BcD1K9fU", "ZblFXnv8eAA", "WlTlUseVt7E"] {
            let t0 = Instant::now();
            let (url, ua) = rt.block_on(client.resolve_video_stream(vid)).unwrap();
            let resolve_ms = t0.elapsed().as_millis();

            let stop = Arc::new(AtomicBool::new(false));
            let proxy = RangeProxy::start(url, ua, stop.clone()).unwrap();

            let t1 = Instant::now();
            let output = Command::new("ffmpeg")
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-threads",
                    "2",
                    "-rw_timeout",
                    "10000000",
                    "-ss",
                    "10.00",
                    "-i",
                    &proxy.local_url,
                    "-an",
                    "-sn",
                    "-dn",
                    "-vf",
                    "scale=854:480:force_original_aspect_ratio=decrease:flags=fast_bilinear,pad=854:480:(ow-iw)/2:(oh-ih)/2:black,fps=30",
                    "-frames:v",
                    "5",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "rgb24",
                    "-",
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .output()
                .unwrap();
            let decode_ms = t1.elapsed().as_millis();
            stop.store(true, Ordering::SeqCst);

            let stderr = String::from_utf8_lossy(&output.stderr);
            eprintln!(
                "vid={vid} resolve={resolve_ms}ms decode5frames={decode_ms}ms bytes={} stderr={stderr}",
                output.stdout.len()
            );
            assert!(output.status.success(), "ffmpeg failed for {vid}: {stderr}");
            assert_eq!(output.stdout.len(), FRAME_BYTES * 5);
            assert!(
                decode_ms < 8000,
                "decode took too long for {vid}: {decode_ms}ms"
            );
        }
    }
}
