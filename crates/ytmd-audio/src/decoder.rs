use crate::stream_source::{BufferedHttpStream, PagedStreamReader};
use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{Receiver, Sender};
use rodio::Source;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};
use tracing::{debug, warn};

pub struct DecodeControl {
    pub cancel: Arc<AtomicBool>,
    pub flush: Arc<AtomicBool>,
    pub seek_ms: Arc<AtomicI64>,
    pub seek_base_ms: Arc<AtomicU64>,
    pub played_samples: Arc<AtomicU64>,
    pub sample_rate: u32,
    pub channels: u16,
    pub active: Arc<AtomicBool>,
    pub eof_reached: Arc<AtomicBool>,
    pub decode_error: Arc<Mutex<Option<String>>>,
}

impl DecodeControl {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.active.store(false, Ordering::SeqCst);
    }

    pub fn request_seek(&self, secs: f64) {
        let ms = (secs.max(0.0) * 1000.0) as u64;
        self.seek_base_ms.store(ms, Ordering::SeqCst);
        self.played_samples.store(0, Ordering::SeqCst);
        self.flush.store(true, Ordering::SeqCst);
        self.seek_ms.store(ms as i64, Ordering::SeqCst);
    }

    pub fn position_secs(&self) -> f64 {
        let base = self.seek_base_ms.load(Ordering::Relaxed) as f64 / 1000.0;
        let samples = self.played_samples.load(Ordering::Relaxed) as f64;
        let denom = (self.sample_rate.max(1) as f64) * (self.channels.max(1) as f64);
        base + (samples / denom)
    }

    pub fn is_eof(&self) -> bool {
        self.eof_reached.load(Ordering::Relaxed)
    }

    pub fn last_error(&self) -> Option<String> {
        self.decode_error.lock().ok().and_then(|g| g.clone())
    }
}

pub fn hint_from_mime(mime_type: &str) -> Hint {
    let mut hint = Hint::new();
    let lower = mime_type.to_ascii_lowercase();
    if lower.contains("video/mp4") {
        hint.with_extension("mp4");
    } else if lower.contains("mp4") || lower.contains("m4a") {
        hint.with_extension("m4a");
    } else if lower.contains("webm") {
        hint.with_extension("webm");
    } else if lower.contains("ogg") {
        hint.with_extension("ogg");
    } else if lower.contains("mpeg") || lower.contains("mp3") {
        hint.with_extension("mp3");
    } else if lower.contains("flac") {
        hint.with_extension("flac");
    }
    hint
}

pub struct OpenedStream {
    pub source: PcmStreamSource,
    pub control: Arc<DecodeControl>,
}

struct ProbedFormat {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    time_base: Option<TimeBase>,
}

fn probe_media_source(media_source: Box<dyn MediaSource>, mime_type: &str) -> Result<ProbedFormat> {
    let mss = MediaSourceStream::new(media_source, Default::default());
    let hint = hint_from_mime(mime_type);
    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let metadata_opts = MetadataOptions::default();

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &metadata_opts)
        .context("Symphonia failed to probe audio format")?;

    let format = probed.format;
    let codecs = symphonia::default::get_codecs();
    let mut selected = None;
    for t in format.tracks() {
        if t.codec_params.codec == CODEC_TYPE_NULL || t.codec_params.sample_rate.is_none() {
            continue;
        }
        if let Ok(decoder) = codecs.make(&t.codec_params, &DecoderOptions::default()) {
            let sample_rate = t.codec_params.sample_rate.unwrap();
            let channels = t
                .codec_params
                .channels
                .map(|c| c.count() as u16)
                .unwrap_or(2);
            let time_base = t.codec_params.time_base;
            selected = Some((t.id, sample_rate, channels, time_base, decoder));
            break;
        }
    }

    let (track_id, sample_rate, channels, time_base, decoder) =
        selected.ok_or_else(|| anyhow!("No supported audio track found"))?;

    Ok(ProbedFormat {
        format,
        decoder,
        track_id,
        sample_rate,
        channels,
        time_base,
    })
}

/// Streams larger than 6 MB use `PagedStreamReader` (capped at 4 MB LRU RAM)
/// instead of buffering the entire file in memory.
const LONG_STREAM_RAM_THRESHOLD: u64 = 6 * 1024 * 1024;

pub fn open_decode_session(
    url: String,
    mime_type: String,
    user_agent: String,
    content_length: Option<u64>,
) -> Result<OpenedStream> {
    let cancel = Arc::new(AtomicBool::new(false));
    if content_length
        .map(|len| len > LONG_STREAM_RAM_THRESHOLD)
        .unwrap_or(false)
    {
        let reader = PagedStreamReader::open_url(url, user_agent, content_length)
            .context("Failed to open paged HTTP audio stream for long track")?;
        return open_decode_internal(Box::new(reader), None, None, &mime_type, cancel);
    }
    let reader = BufferedHttpStream::open_url(url, user_agent, content_length, cancel.clone())
        .context("Failed to open buffered HTTP audio stream")?;
    let stream_template = reader.clone_at_start();
    open_decode_internal(
        Box::new(reader),
        Some(stream_template),
        None,
        &mime_type,
        cancel,
    )
}

pub fn open_decode_prefetched(
    stream: BufferedHttpStream,
    mime_type: String,
    cancel: Arc<AtomicBool>,
) -> Result<OpenedStream> {
    let stream_template = stream.clone_at_start();
    open_decode_internal(
        Box::new(stream),
        Some(stream_template),
        None,
        &mime_type,
        cancel,
    )
}

pub fn open_decode_file(path: std::path::PathBuf) -> Result<OpenedStream> {
    let cancel = Arc::new(AtomicBool::new(false));
    let file = std::fs::File::open(&path)
        .with_context(|| format!("Failed to open offline audio file {}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a")
        .to_string();
    open_decode_internal(Box::new(file), None, Some(path), &ext, cancel)
}

pub fn open_decode_from_media_source(
    media_source: Box<dyn MediaSource>,
    mime_type: &str,
    cancel: Arc<AtomicBool>,
) -> Result<OpenedStream> {
    open_decode_internal(media_source, None, None, mime_type, cancel)
}

fn open_decode_internal(
    media_source: Box<dyn MediaSource>,
    stream_template: Option<BufferedHttpStream>,
    file_path: Option<std::path::PathBuf>,
    mime_type: &str,
    cancel: Arc<AtomicBool>,
) -> Result<OpenedStream> {
    let probed = probe_media_source(media_source, mime_type)?;
    let (tx, rx) = crossbeam_channel::bounded::<Vec<f32>>(16);
    let flush = Arc::new(AtomicBool::new(false));
    let control = Arc::new(DecodeControl {
        cancel,
        flush: flush.clone(),
        seek_ms: Arc::new(AtomicI64::new(-1)),
        seek_base_ms: Arc::new(AtomicU64::new(0)),
        played_samples: Arc::new(AtomicU64::new(0)),
        sample_rate: probed.sample_rate,
        channels: probed.channels,
        active: Arc::new(AtomicBool::new(true)),
        eof_reached: Arc::new(AtomicBool::new(false)),
        decode_error: Arc::new(Mutex::new(None)),
    });

    let ctrl_thread = control.clone();
    let mime_owned = mime_type.to_string();
    std::thread::Builder::new()
        .name("ytmd-decode-thread".into())
        .spawn(move || {
            decode_loop(
                probed,
                stream_template,
                file_path,
                mime_owned,
                tx,
                ctrl_thread,
            );
        })?;

    let source = PcmStreamSource::new(
        rx,
        control.channels,
        control.sample_rate,
        control.active.clone(),
        flush,
        control.played_samples.clone(),
    );
    Ok(OpenedStream { source, control })
}

fn decode_loop(
    mut probed: ProbedFormat,
    stream_template: Option<BufferedHttpStream>,
    file_path: Option<std::path::PathBuf>,
    mime_type: String,
    tx: Sender<Vec<f32>>,
    control: Arc<DecodeControl>,
) {
    let mut consecutive_errors = 0usize;
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut skip_until_ms: Option<u64> = None;
    let mut current_packet_ms: u64 = 0;

    loop {
        if control.cancel.load(Ordering::Relaxed) {
            break;
        }

        let pending_seek = control.seek_ms.swap(-1, Ordering::SeqCst);
        if pending_seek >= 0 {
            let target_ms = pending_seek as u64;
            let target_time = Time::new(target_ms / 1000, (target_ms % 1000) as f64 / 1000.0);
            match probed.format.seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: target_time,
                    track_id: Some(probed.track_id),
                },
            ) {
                Ok(seeked) => {
                    probed.decoder.reset();
                    let actual_ms = probed
                        .time_base
                        .map(|tb| {
                            let t = tb.calc_time(seeked.actual_ts);
                            t.seconds * 1000 + (t.frac * 1000.0) as u64
                        })
                        .unwrap_or(target_ms);
                    debug!("Native container seek to {target_ms}ms landed at {actual_ms}ms");
                    current_packet_ms = actual_ms;
                    skip_until_ms = if actual_ms + 250 < target_ms {
                        Some(target_ms)
                    } else {
                        None
                    };
                    control.seek_base_ms.store(actual_ms, Ordering::SeqCst);
                    control.played_samples.store(0, Ordering::SeqCst);
                }
                Err(seek_err) => {
                    debug!("Container seek unavailable ({seek_err}), falling back to packet scan");
                    if target_ms < current_packet_ms {
                        if let Some(ref tpl) = stream_template {
                            debug!("Reopening buffered stream from start for backward seek to {target_ms}ms");
                            match probe_media_source(Box::new(tpl.clone_at_start()), &mime_type) {
                                Ok(new_probed) => {
                                    probed = new_probed;
                                    current_packet_ms = 0;
                                    skip_until_ms = Some(target_ms);
                                }
                                Err(e) => warn!("Failed to reopen stream for backward seek: {e}"),
                            }
                        } else if let Some(ref path) = file_path {
                            if let Ok(file) = std::fs::File::open(path) {
                                match probe_media_source(Box::new(file), &mime_type) {
                                    Ok(new_probed) => {
                                        probed = new_probed;
                                        current_packet_ms = 0;
                                        skip_until_ms = Some(target_ms);
                                    }
                                    Err(e) => {
                                        warn!(
                                            "Failed to reopen offline file for backward seek: {e}"
                                        )
                                    }
                                }
                            }
                        }
                    } else {
                        debug!("Fast-forwarding packets to {target_ms}ms");
                        skip_until_ms = Some(target_ms);
                    }
                    control.seek_base_ms.store(target_ms, Ordering::SeqCst);
                    control.played_samples.store(0, Ordering::SeqCst);
                }
            }
        }

        let packet = match probed.format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                debug!("Reached EOF in audio stream");
                control.eof_reached.store(true, Ordering::SeqCst);
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                probed.decoder.reset();
                continue;
            }
            Err(e) => {
                warn!("Error reading next packet: {e}");
                if let Ok(mut err) = control.decode_error.lock() {
                    *err = Some(format!("Stream read error: {e}"));
                }
                break;
            }
        };

        if packet.track_id() != probed.track_id {
            continue;
        }

        if let Some(tb) = probed.time_base {
            let t = tb.calc_time(packet.ts());
            current_packet_ms = t.seconds * 1000 + (t.frac * 1000.0) as u64;
        }

        if let Some(target) = skip_until_ms {
            if current_packet_ms < target {
                continue;
            }
            probed.decoder.reset();
            control
                .seek_base_ms
                .store(current_packet_ms, Ordering::SeqCst);
            control.played_samples.store(0, Ordering::SeqCst);
            skip_until_ms = None;
        }

        match probed.decoder.decode(&packet) {
            Ok(decoded) => {
                consecutive_errors = 0;
                let spec = *decoded.spec();
                let duration = decoded.capacity() as u64;
                let buf =
                    sample_buf.get_or_insert_with(|| SampleBuffer::<f32>::new(duration, spec));
                if buf.capacity() < decoded.frames() {
                    *buf = SampleBuffer::<f32>::new(duration, spec);
                }
                buf.copy_interleaved_ref(decoded);
                let samples = buf.samples().to_vec();
                if samples.is_empty() {
                    continue;
                }

                let mut chunk = samples;
                while !control.cancel.load(Ordering::Relaxed) {
                    if control.seek_ms.load(Ordering::Relaxed) >= 0 {
                        break;
                    }
                    match tx.send_timeout(chunk, Duration::from_millis(25)) {
                        Ok(()) => break,
                        Err(crossbeam_channel::SendTimeoutError::Timeout(returned)) => {
                            chunk = returned;
                        }
                        Err(crossbeam_channel::SendTimeoutError::Disconnected(_)) => {
                            control.active.store(false, Ordering::SeqCst);
                            return;
                        }
                    }
                }
            }
            Err(SymphoniaError::DecodeError(e)) => {
                consecutive_errors += 1;
                warn!("Audio decode error ({consecutive_errors}): {e}");
                if consecutive_errors > 5 {
                    if let Ok(mut err) = control.decode_error.lock() {
                        *err = Some(format!("Audio decode error: {e}"));
                    }
                    break;
                }
            }
            Err(SymphoniaError::IoError(e)) => {
                if let Ok(mut err) = control.decode_error.lock() {
                    *err = Some(format!("Audio IO error: {e}"));
                }
                break;
            }
            Err(e) => {
                warn!("Fatal decoder error: {e}");
                if let Ok(mut err) = control.decode_error.lock() {
                    *err = Some(format!("Fatal decoder error: {e}"));
                }
                break;
            }
        }
    }

    control.active.store(false, Ordering::SeqCst);
}

pub struct PcmStreamSource {
    rx: Receiver<Vec<f32>>,
    current_buf: Vec<f32>,
    cursor: usize,
    channels: u16,
    sample_rate: u32,
    active: Arc<AtomicBool>,
    flush: Arc<AtomicBool>,
    played_samples: Arc<AtomicU64>,
}

impl PcmStreamSource {
    pub fn new(
        rx: Receiver<Vec<f32>>,
        channels: u16,
        sample_rate: u32,
        active: Arc<AtomicBool>,
        flush: Arc<AtomicBool>,
        played_samples: Arc<AtomicU64>,
    ) -> Self {
        Self {
            rx,
            current_buf: Vec::new(),
            cursor: 0,
            channels,
            sample_rate,
            active,
            flush,
            played_samples,
        }
    }

    pub fn channel_count(&self) -> u16 {
        self.channels
    }

    pub fn rate_hz(&self) -> u32 {
        self.sample_rate
    }
}

impl Iterator for PcmStreamSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.flush.swap(false, Ordering::SeqCst) {
                self.current_buf.clear();
                self.cursor = 0;
                while self.rx.try_recv().is_ok() {}
            }

            if self.cursor < self.current_buf.len() {
                let sample = self.current_buf[self.cursor];
                self.cursor += 1;
                self.played_samples.fetch_add(1, Ordering::Relaxed);
                return Some(sample);
            }

            match self.rx.try_recv() {
                Ok(buf) => {
                    self.current_buf = buf;
                    self.cursor = 0;
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {
                    if self.active.load(Ordering::Relaxed) {
                        if let Ok(buf) = self.rx.recv_timeout(Duration::from_millis(5)) {
                            self.current_buf = buf;
                            self.cursor = 0;
                            continue;
                        }
                        return Some(0.0);
                    }
                    return None;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => return None,
            }
        }
    }
}

impl Source for PcmStreamSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_stream_source_flushes_stale_samples_on_seek() {
        let (tx, rx) = crossbeam_channel::bounded(4);
        let active = Arc::new(AtomicBool::new(true));
        let flush = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicU64::new(0));
        tx.send(vec![0.1, 0.2, 0.3]).unwrap();
        tx.send(vec![0.4, 0.5]).unwrap();

        let mut src =
            PcmStreamSource::new(rx, 2, 48000, active.clone(), flush.clone(), played.clone());
        assert_eq!(src.next(), Some(0.1));

        // Trigger flush and push post-seek audio
        flush.store(true, Ordering::SeqCst);
        tx.send(vec![0.9]).unwrap();
        // Wait: flush drains rx including 0.9 if pushed before flush runs; let's test draining stale first
        assert_eq!(src.next(), Some(0.0)); // drained stale + 0.9, active -> 0.0

        tx.send(vec![0.88]).unwrap();
        assert_eq!(src.next(), Some(0.88));
        active.store(false, Ordering::SeqCst);
        assert_eq!(src.next(), None);
    }
}
