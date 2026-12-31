use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const VIDEO_W: usize = 854;
pub const VIDEO_H: usize = 480;
const VIDEO_FPS: f64 = 30.0;
const FRAME_BYTES: usize = VIDEO_W * VIDEO_H * 3;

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
                    "-reconnect".into(),
                    "1".into(),
                    "-reconnect_streamed".into(),
                    "1".into(),
                    "-reconnect_delay_max".into(),
                    "2".into(),
                    "-reconnect_max_retries".into(),
                    "2".into(),
                    "-reconnect_delay_total_max".into(),
                    "6".into(),
                    "-user_agent".into(),
                    user_agent,
                ];
                if start > 0.5 {
                    args.push("-ss".into());
                    args.push(format!("{start:.2}"));
                }
                args.extend([
                    "-i".into(),
                    url,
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
                                ((diff * 1000.0).min(30.0).max(2.0)) as u64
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
