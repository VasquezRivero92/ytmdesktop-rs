use crate::ring_buffer::{pcm_ring_buffer, PcmConsumer, PcmProducer};
use crate::stream_source::{BufferedHttpStream, PagedStreamReader};
use anyhow::{anyhow, Context, Result};
use rodio::Source;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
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

// Nonnegative values are pending seek targets in milliseconds. Only the
// decoder publishes boundaries and only the audio consumer acknowledges them.
const SEEK_IDLE: i64 = -1;
const SEEK_READY: i64 = -2;

pub struct SeekSignal {
    target: AtomicI64,
    boundary: AtomicUsize,
}

impl Default for SeekSignal {
    fn default() -> Self {
        Self {
            target: AtomicI64::new(SEEK_IDLE),
            boundary: AtomicUsize::new(0),
        }
    }
}

impl SeekSignal {
    fn publish(&self, target: i64, producer: &PcmProducer) -> bool {
        self.boundary
            .store(producer.write_position(), Ordering::Relaxed);
        self.target
            .compare_exchange(target, SEEK_READY, Ordering::Release, Ordering::Relaxed)
            .is_ok()
    }
}

pub struct DecodeControl {
    pub cancel: Arc<AtomicBool>,
    pub seek: Arc<SeekSignal>,
    pub seek_base_ms: Arc<AtomicU64>,
    pub played_samples: Arc<AtomicU64>,
    pub underrun_samples: Arc<AtomicU64>,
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
        let ms = (secs.max(0.0) * 1000.0) as i64;
        self.seek_base_ms.store(ms as u64, Ordering::SeqCst);
        self.played_samples.store(0, Ordering::SeqCst);
        self.seek.target.store(ms, Ordering::Release);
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

    pub fn underrun_samples(&self) -> u64 {
        self.underrun_samples.load(Ordering::Relaxed)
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
    } else if lower.contains("wav") {
        hint.with_extension("wav");
    } else if lower.contains("flac") {
        hint.with_extension("flac");
    }
    hint
}

pub struct OpenedStream {
    pub source: PcmStreamSource,
    pub control: Arc<DecodeControl>,
    pub stream_template: Option<BufferedHttpStream>,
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
const PCM_RING_CAPACITY: usize = 65_536;
const PCM_SCRATCH_LEN: usize = 256;

pub fn open_decode_session(
    url: String,
    mime_type: String,
    user_agent: String,
    content_length: Option<u64>,
) -> Result<OpenedStream> {
    open_decode_session_cancellable(
        url,
        mime_type,
        user_agent,
        content_length,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn open_decode_session_cancellable(
    url: String,
    mime_type: String,
    user_agent: String,
    content_length: Option<u64>,
    cancel: Arc<AtomicBool>,
) -> Result<OpenedStream> {
    if cancel.load(Ordering::Acquire) {
        return Err(anyhow!("Stream open cancelled"));
    }
    if content_length
        .map(|len| len > LONG_STREAM_RAM_THRESHOLD)
        .unwrap_or(false)
    {
        let reader = PagedStreamReader::open_url(url, user_agent, content_length, cancel.clone())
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
    if cancel.load(Ordering::Acquire) {
        return Err(anyhow!("Stream open cancelled"));
    }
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
    open_decode_file_cancellable(path, Arc::new(AtomicBool::new(false)))
}

pub fn open_decode_file_cancellable(
    path: std::path::PathBuf,
    cancel: Arc<AtomicBool>,
) -> Result<OpenedStream> {
    if cancel.load(Ordering::Acquire) {
        return Err(anyhow!("File open cancelled"));
    }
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
    if cancel.load(Ordering::Acquire) {
        return Err(anyhow!("Stream open cancelled"));
    }
    let probed = probe_media_source(media_source, mime_type)?;
    if cancel.load(Ordering::Acquire) {
        return Err(anyhow!("Stream open cancelled"));
    }
    let (producer, consumer) = pcm_ring_buffer(PCM_RING_CAPACITY);
    let seek = Arc::new(SeekSignal::default());
    let underrun_samples = Arc::new(AtomicU64::new(0));
    let control = Arc::new(DecodeControl {
        cancel,
        seek: seek.clone(),
        seek_base_ms: Arc::new(AtomicU64::new(0)),
        played_samples: Arc::new(AtomicU64::new(0)),
        underrun_samples: underrun_samples.clone(),
        sample_rate: probed.sample_rate,
        channels: probed.channels,
        active: Arc::new(AtomicBool::new(true)),
        eof_reached: Arc::new(AtomicBool::new(false)),
        decode_error: Arc::new(Mutex::new(None)),
    });

    let ctrl_thread = control.clone();
    let tpl_for_decode = stream_template.as_ref().map(|t| t.clone_at_start());
    let mime_owned = mime_type.to_string();
    std::thread::Builder::new()
        .name("ytmd-decode-thread".into())
        .spawn(move || {
            decode_loop(
                probed,
                tpl_for_decode,
                file_path,
                mime_owned,
                producer,
                ctrl_thread,
            );
        })?;

    let source = PcmStreamSource::new(
        consumer,
        control.channels,
        control.sample_rate,
        control.active.clone(),
        seek,
        control.played_samples.clone(),
        underrun_samples,
    );
    Ok(OpenedStream {
        source,
        control,
        stream_template,
    })
}

fn decode_loop(
    mut probed: ProbedFormat,
    stream_template: Option<BufferedHttpStream>,
    file_path: Option<std::path::PathBuf>,
    mime_type: String,
    mut producer: PcmProducer,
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

        let pending_seek = control.seek.target.load(Ordering::Acquire);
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
            if !control.seek.publish(pending_seek, &producer) {
                // A newer seek superseded this one while the decoder repositioned.
                continue;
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
                let samples = buf.samples();
                if samples.is_empty() {
                    continue;
                }

                let mut offset = 0usize;
                while offset < samples.len() && !control.cancel.load(Ordering::Relaxed) {
                    if control.seek.target.load(Ordering::Acquire) >= 0 {
                        break;
                    }
                    // Publish complete interleaved frames even when the ring is nearly full.
                    let channels = control.channels.max(1) as usize;
                    let free = producer.available_write();
                    let end = samples.len().min(offset + free - free % channels);
                    let pushed = producer.push_slice(&samples[offset..end]);
                    if pushed > 0 {
                        offset += pushed;
                    } else {
                        std::thread::sleep(Duration::from_millis(4));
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
    consumer: PcmConsumer,
    scratch: [f32; PCM_SCRATCH_LEN],
    buf_len: usize,
    cursor: usize,
    channels: u16,
    sample_rate: u32,
    active: Arc<AtomicBool>,
    seek: Arc<SeekSignal>,
    played_samples: Arc<AtomicU64>,
    underrun_samples: Arc<AtomicU64>,
    pending_played: u64,
    pending_underruns: u64,
    silence_left: usize,
    starved: bool,
}

impl PcmStreamSource {
    pub fn new(
        consumer: PcmConsumer,
        channels: u16,
        sample_rate: u32,
        active: Arc<AtomicBool>,
        seek: Arc<SeekSignal>,
        played_samples: Arc<AtomicU64>,
        underrun_samples: Arc<AtomicU64>,
    ) -> Self {
        Self {
            consumer,
            scratch: [0.0; PCM_SCRATCH_LEN],
            buf_len: 0,
            cursor: 0,
            channels,
            sample_rate,
            active,
            seek,
            played_samples,
            underrun_samples,
            pending_played: 0,
            pending_underruns: 0,
            silence_left: 0,
            starved: false,
        }
    }

    pub(crate) fn has_buffered_frame(&self) -> bool {
        self.buf_len - self.cursor + self.consumer.available_read()
            >= usize::from(self.channels.max(1))
    }

    pub(crate) fn is_starved(&self) -> bool {
        self.starved
    }

    pub fn channel_count(&self) -> u16 {
        self.channels
    }

    pub fn rate_hz(&self) -> u32 {
        self.sample_rate
    }

    #[inline]
    fn flush_counters(&mut self) {
        if self.pending_played > 0 {
            self.played_samples
                .fetch_add(self.pending_played, Ordering::Relaxed);
            self.pending_played = 0;
        }
        if self.pending_underruns > 0 {
            self.underrun_samples
                .fetch_add(self.pending_underruns, Ordering::Relaxed);
            self.pending_underruns = 0;
        }
    }
}

impl Iterator for PcmStreamSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let target = self.seek.target.load(Ordering::Acquire);
        if target != SEEK_IDLE {
            if target != SEEK_READY
                || self
                    .seek
                    .target
                    .compare_exchange(SEEK_READY, SEEK_IDLE, Ordering::Acquire, Ordering::Relaxed)
                    .is_err()
            {
                if !self.active.load(Ordering::Acquire)
                    && self.seek.target.load(Ordering::Acquire) != SEEK_READY
                {
                    return None;
                }
                self.starved = true;
                let channels = self.channels.max(1) as usize;
                self.silence_left = if self.silence_left > 0 {
                    self.silence_left - 1
                } else {
                    (channels - (self.cursor + 1) % channels) % channels
                };
                self.cursor = 0;
                self.buf_len = 0;
                self.pending_played = 0;
                return Some(0.0);
            }
            // Finish the in-flight frame before restarting from channel zero.
            if self.silence_left == 0 {
                let channels = self.channels.max(1) as usize;
                self.silence_left = (channels - self.cursor % channels) % channels;
            }
            self.buf_len = 0;
            self.cursor = 0;
            self.pending_played = 0;
            self.consumer
                .discard_before(self.seek.boundary.load(Ordering::Acquire));
        }

        if self.silence_left > 0 {
            self.silence_left -= 1;
            self.pending_underruns += 1;
            self.starved = true;
            return Some(0.0);
        }

        if self.cursor >= self.buf_len {
            let channels = self.channels.max(1) as usize;
            let block = PCM_SCRATCH_LEN - PCM_SCRATCH_LEN % channels;
            let mut popped = self.consumer.pop_slice(&mut self.scratch[..block]);
            if popped == 0 && !self.active.load(Ordering::Acquire) {
                // The producer may have published its last block between our first
                // read and the acquire of the terminal flag. Drain it before EOF.
                popped = self.consumer.pop_slice(&mut self.scratch[..block]);
                if popped == 0 {
                    self.flush_counters();
                    return None;
                }
            }
            if popped == 0 {
                self.starved = true;
                self.silence_left = channels - 1;
                self.pending_underruns += 1;
                if self.pending_played > 0 || self.pending_underruns >= PCM_SCRATCH_LEN as u64 {
                    self.flush_counters();
                }
                return Some(0.0);
            }
            self.flush_counters();
            self.starved = false;
            self.buf_len = popped;
            self.cursor = 0;
        }
        let sample = self.scratch[self.cursor];
        self.cursor += 1;
        self.pending_played += 1;
        Some(sample)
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

    // Three one-second regions with distinct, exactly representable stereo values.
    // This is a decoder fixture only. It never opens an output device.
    fn seek_fixture() -> std::io::Cursor<Vec<u8>> {
        let rate = 48_000u32;
        let len = 3 * rate * 4;
        let mut data = Vec::with_capacity((44 + len) as usize);
        data.extend_from_slice(b"RIFF");
        data.extend_from_slice(&(36 + len).to_le_bytes());
        data.extend_from_slice(b"WAVEfmt ");
        data.extend_from_slice(&16u32.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data.extend_from_slice(&2u16.to_le_bytes());
        data.extend_from_slice(&rate.to_le_bytes());
        data.extend_from_slice(&(rate * 4).to_le_bytes());
        data.extend_from_slice(&4u16.to_le_bytes());
        data.extend_from_slice(&16u16.to_le_bytes());
        data.extend_from_slice(b"data");
        data.extend_from_slice(&len.to_le_bytes());
        for marker in [4096i16, 8192, 12288] {
            for _ in 0..rate {
                data.extend_from_slice(&marker.to_le_bytes());
                data.extend_from_slice(&(-marker).to_le_bytes());
            }
        }
        std::io::Cursor::new(data)
    }

    #[test]
    fn real_decoder_seeks_forward_and_backward_with_paused_consumer() {
        let OpenedStream {
            mut source,
            control,
            ..
        } = open_decode_from_media_source(
            Box::new(seek_fixture()),
            "audio/wav",
            Default::default(),
        )
        .unwrap();
        let wait_for = |condition: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while !condition() {
                if std::time::Instant::now() >= deadline {
                    control.cancel();
                    panic!("decoder did not progress: {:?}", control.last_error());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        wait_for(&|| source.consumer.available_read() == PCM_RING_CAPACITY);
        assert_eq!(source.next(), Some(0.125));
        assert_eq!(source.next(), Some(-0.125));
        for (pos, expected) in [(1.5, 0.25), (0.25, 0.125), (2.2, 0.375)] {
            control.request_seek(pos);
            wait_for(&|| control.seek.target.load(Ordering::Acquire) == SEEK_READY);
            let mut frame = [source.next().unwrap(), source.next().unwrap()];
            if source.is_starved() {
                wait_for(&|| source.consumer.available_read() >= 2);
                frame = [source.next().unwrap(), source.next().unwrap()];
            }
            assert_eq!(frame, [expected, -expected], "wrong region at {pos}");
            assert!((control.position_secs() - pos).abs() < 0.1);
        }
        control.cancel();
    }

    #[test]
    fn pcm_stream_source_flushes_stale_samples_on_seek() {
        let (mut prod, cons) = pcm_ring_buffer(256);
        let active = Arc::new(AtomicBool::new(true));
        let seek = Arc::new(SeekSignal::default());
        let played = Arc::new(AtomicU64::new(0));
        let underruns = Arc::new(AtomicU64::new(0));
        prod.push_slice(&[0.1, 0.2, 0.3, 0.4, 0.5]);

        let mut src = PcmStreamSource::new(
            cons,
            2,
            48000,
            active.clone(),
            seek.clone(),
            played.clone(),
            underruns,
        );
        assert_eq!(src.next(), Some(0.1));

        // Trigger flush; stale samples are cleared without blocking.
        seek.target.store(500, Ordering::Release);
        assert_eq!(src.next(), Some(0.0));

        assert!(seek.publish(500, &prod));
        prod.push_slice(&[0.88, 0.77]);
        assert_eq!(src.next(), Some(0.88));
        assert_eq!(src.next(), Some(0.77));
        active.store(false, Ordering::SeqCst);
        assert_eq!(src.next(), None);
    }

    #[test]
    fn paused_seek_keeps_new_pcm_and_skips_superseded_positions() {
        let (mut tx, rx) = pcm_ring_buffer(256);
        let seek = Arc::new(SeekSignal::default());
        let mut src = PcmStreamSource::new(
            rx,
            2,
            48000,
            Default::default(),
            seek.clone(),
            Default::default(),
            Default::default(),
        );
        tx.push_slice(&[0.1, 0.2, 0.3, 0.4]);
        assert_eq!(src.next(), Some(0.1));
        assert_eq!(src.next(), Some(0.2));
        tx.push_slice(&[0.5, 0.6]);
        seek.target.store(500, Ordering::Release);
        assert!(seek.publish(500, &tx));
        tx.push_slice(&[0.7, 0.8]);
        seek.target.store(750, Ordering::Release);
        assert!(!seek.publish(500, &tx));
        assert!(seek.publish(750, &tx));
        tx.push_slice(&[0.9, 1.0]);
        assert_eq!(src.collect::<Vec<_>>(), [0.9, 1.0]);
    }

    #[test]
    fn underrun_recovery_aligns_channels_and_does_not_skip_buffering() {
        use crate::dsp::{DspSource, SharedDsp};
        let (mut tx, rx) = pcm_ring_buffer(256);
        let active = Arc::new(AtomicBool::new(true));
        let underruns = Arc::new(AtomicU64::new(0));
        let played = Arc::new(AtomicU64::new(0));
        let src = PcmStreamSource::new(
            rx,
            2,
            8000,
            active.clone(),
            Default::default(),
            played.clone(),
            underruns.clone(),
        );
        let shared = SharedDsp::new();
        shared.set_skip_silence(true);
        let mut dsp = DspSource::new(src, shared).with_underrun_check(PcmStreamSource::is_starved);
        for _ in 0..8001 {
            assert_eq!(dsp.next(), Some(0.0));
        }
        tx.push_slice(&[0.125, -0.25]);
        active.store(false, Ordering::Release);
        assert_eq!(dsp.next(), Some(0.0));
        assert_eq!(dsp.next(), Some(0.125));
        assert_eq!(dsp.next(), Some(-0.25));
        assert_eq!(dsp.next(), None);
        assert_eq!(underruns.load(Ordering::Relaxed), 8002);
        assert_eq!(played.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn pcm_stream_source_never_blocks_on_empty_ring() {
        let (_prod, cons) = pcm_ring_buffer(256);
        let active = Arc::new(AtomicBool::new(true));
        let seek = Arc::new(SeekSignal::default());
        let played = Arc::new(AtomicU64::new(0));
        let underruns = Arc::new(AtomicU64::new(0));

        let mut src = PcmStreamSource::new(
            cons,
            2,
            48000,
            active.clone(),
            seek,
            played,
            underruns.clone(),
        );

        let started = std::time::Instant::now();
        for _ in 0..10_000 {
            assert_eq!(src.next(), Some(0.0));
        }
        assert!(started.elapsed() < Duration::from_millis(50));
        assert!(underruns.load(Ordering::Relaxed) >= 9_700);
    }
}
