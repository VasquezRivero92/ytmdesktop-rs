use ytmd_core::store::GaplessToken;
pub mod decoder;
pub mod dsp;
pub mod gapless;
pub mod ring_buffer;
pub mod stream_source;

use anyhow::{anyhow, Result};
use crossbeam_channel::{self as channel, Receiver, Sender, TrySendError};
use decoder::{
    open_decode_file_cancellable, open_decode_prefetched, open_decode_session_cancellable,
    DecodeControl, OpenedStream,
};
use dsp::{SharedDsp, VISUALIZER_BANDS};
use gapless::{GaplessChainSource, GaplessQueued, GaplessSlot, GaplessTransition};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{OutputStream, OutputStreamHandle, Sink};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use stream_source::BufferedHttpStream;
use tracing::{error, info, warn};

const COMMAND_CHANNEL_CAPACITY: usize = 256;
const CRITICAL_COMMAND_CAPACITY: usize = 64;
const DEVICE_HEALTH_INTERVAL: Duration = Duration::from_millis(1000);
const RECOVERY_BACKOFF_MS: [u64; 5] = [500, 1000, 2000, 4000, 5000];

pub fn list_output_devices() -> Vec<String> {
    let host = rodio::cpal::default_host();
    match host.output_devices() {
        Ok(devs) => devs.filter_map(|d| d.name().ok()).collect(),
        Err(_) => Vec::new(),
    }
}

fn default_output_device_name() -> Option<String> {
    let host = rodio::cpal::default_host();
    host.default_output_device().and_then(|d| d.name().ok())
}

struct ActiveOutput {
    _stream: OutputStream,
    handle: OutputStreamHandle,
    device_name: Option<String>,
    device_fingerprint: Option<String>,
}

fn device_fingerprint_for(dev: &rodio::cpal::Device, name: Option<&str>) -> Option<String> {
    let base = name?;
    match dev.default_output_config() {
        Ok(cfg) => Some(format!(
            "{base}|{}ch|{}hz",
            cfg.channels(),
            cfg.sample_rate().0
        )),
        Err(_) => Some(base.to_string()),
    }
}

fn open_output_stream_validated(device_name: Option<&str>) -> Result<ActiveOutput> {
    if let Some(target) = device_name.filter(|s| !s.trim().is_empty()) {
        let host = rodio::cpal::default_host();
        let devs = host
            .output_devices()
            .map_err(|e| anyhow!("Failed to enumerate audio output devices: {e}"))?;
        for dev in devs {
            if dev.name().ok().as_deref() == Some(target) {
                let (stream, handle) = OutputStream::try_from_device(&dev)?;
                // Validate that a Sink can actually be created on this output handle
                let _probe = Sink::try_new(&handle)?;
                let device_fingerprint = device_fingerprint_for(&dev, Some(target));
                info!("Opened audio output device: {target}");
                return Ok(ActiveOutput {
                    _stream: stream,
                    handle,
                    device_name: Some(target.to_string()),
                    device_fingerprint,
                });
            }
        }
        return Err(anyhow!(
            "Requested audio output device '{target}' not found"
        ));
    }

    let host = rodio::cpal::default_host();
    let default_dev = host.default_output_device();
    let (stream, handle) = OutputStream::try_default()?;
    let _probe = Sink::try_new(&handle)?;
    let actual_name = default_dev
        .as_ref()
        .and_then(|d| d.name().ok())
        .or_else(default_output_device_name);
    let device_fingerprint = default_dev
        .as_ref()
        .and_then(|d| device_fingerprint_for(d, actual_name.as_deref()));
    info!(
        device = actual_name.as_deref().unwrap_or("default"),
        "Opened default audio output device"
    );
    Ok(ActiveOutput {
        _stream: stream,
        handle,
        device_name: actual_name,
        device_fingerprint,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioDeviceState {
    #[default]
    Ready,
    Unavailable,
    Recovering,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioErrorKind {
    StreamExpired,
    DeviceUnavailable,
    Network,
    Decode,
    Other,
}

fn classify_error_kind(msg: &str) -> AudioErrorKind {
    if msg.contains("401")
        || msg.contains("403")
        || msg.contains("expired or forbidden")
        || msg.contains("Stream URL expired")
    {
        AudioErrorKind::StreamExpired
    } else if msg.contains("device") || msg.contains("Device") {
        AudioErrorKind::DeviceUnavailable
    } else if msg.contains("HTTP")
        || msg.contains("network")
        || msg.contains("Stream read error")
        || msg.contains("Truncated")
    {
        AudioErrorKind::Network
    } else if msg.contains("decode") || msg.contains("probe") || msg.contains("Symphonia") {
        AudioErrorKind::Decode
    } else {
        AudioErrorKind::Other
    }
}

#[derive(Debug, Clone, Default)]
pub struct AudioStatus {
    pub generation: u64,
    pub position_secs: f64,
    pub is_playing: bool,
    pub is_finished: bool,
    pub has_track: bool,
    pub last_error: Option<String>,
    pub last_error_kind: Option<AudioErrorKind>,
    pub device_state: AudioDeviceState,
    pub active_device: Option<String>,
    pub underrun_samples: u64,
}

struct PrefetchedTrack {
    video_id: String,
    mime_type: String,
    stream: BufferedHttpStream,
    cancel: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCommandError {
    Full,
    Disconnected,
}

impl std::fmt::Display for AudioCommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full => write!(f, "Audio command queue is full"),
            Self::Disconnected => write!(f, "Audio engine is disconnected"),
        }
    }
}

impl std::error::Error for AudioCommandError {}

enum CriticalAudioCommand {
    Play,
    Pause,
    Stop,
    SetMuted(bool),
    SetOutputDevice(Option<String>),
    Shutdown,
}

#[derive(Default)]
struct LatestAudioControls {
    volume: Option<f32>,
    seek: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct GaplessTransitionEvent {
    pub token: GaplessToken,
    pub generation: u64,
    pub video_id: String,
}

enum AudioCommand {
    LoadAndPlay {
        video_id: Option<String>,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        amplitude: f32,
        muted: bool,
    },
    LoadFileAndPlay {
        path: PathBuf,
        amplitude: f32,
        muted: bool,
    },
    Prefetch {
        video_id: String,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
    },
    StageGaplessNext {
        token: GaplessToken,
        video_id: String,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
    },
    StageGaplessFile {
        token: GaplessToken,
        video_id: String,
        path: PathBuf,
    },
    ClearGaplessNext,
    SetSpeed(f32),
    SetCrossfadeSecs(f32),
}

#[derive(Clone)]
pub struct AudioEngine {
    critical_tx: Sender<CriticalAudioCommand>,
    normal_tx: Sender<AudioCommand>,
    latest_controls: Arc<Mutex<LatestAudioControls>>,
    wake_tx: Sender<()>,
    status: Arc<Mutex<AudioStatus>>,
    gapless_epoch: Arc<AtomicU64>,
    gapless_events: Arc<Mutex<VecDeque<GaplessTransitionEvent>>>,
    dsp: SharedDsp,
}

impl AudioEngine {
    #[cfg(feature = "ui-tests")]
    pub fn silent_for_ui_tests() -> Self {
        Self {
            critical_tx: channel::bounded(CRITICAL_COMMAND_CAPACITY).0,
            normal_tx: channel::bounded(16).0,
            latest_controls: Default::default(),
            wake_tx: channel::bounded(1).0,
            status: Default::default(),
            gapless_epoch: Default::default(),
            gapless_events: Default::default(),
            dsp: SharedDsp::new(),
        }
    }

    pub fn new() -> Result<Self> {
        let (critical_tx, critical_rx) =
            channel::bounded::<CriticalAudioCommand>(CRITICAL_COMMAND_CAPACITY);
        let (normal_tx, normal_rx) = channel::bounded::<AudioCommand>(COMMAND_CHANNEL_CAPACITY);
        let (wake_tx, wake_rx) = channel::bounded::<()>(1);
        let latest_controls = Arc::new(Mutex::new(LatestAudioControls::default()));
        let status = Arc::new(Mutex::new(AudioStatus::default()));
        let gapless_events = Arc::new(Mutex::new(VecDeque::new()));
        let dsp = SharedDsp::new();
        let status_clone = status.clone();
        let gapless_clone = gapless_events.clone();
        let dsp_clone = dsp.clone();
        let latest_clone = latest_controls.clone();

        std::thread::Builder::new()
            .name("ytmd-audio-thread".into())
            .spawn(move || {
                audio_thread_main(
                    critical_rx,
                    normal_rx,
                    wake_rx,
                    latest_clone,
                    status_clone,
                    gapless_clone,
                    dsp_clone,
                );
            })?;

        Ok(Self {
            critical_tx,
            normal_tx,
            latest_controls,
            wake_tx,
            status,
            gapless_epoch: Default::default(),
            gapless_events,
            dsp,
        })
    }

    fn send_critical(
        &self,
        cmd: CriticalAudioCommand,
    ) -> std::result::Result<(), AudioCommandError> {
        self.critical_tx.try_send(cmd).map_err(|err| match err {
            TrySendError::Full(_) => {
                warn!(
                    "Critical audio command queue full ({CRITICAL_COMMAND_CAPACITY}); rejecting command"
                );
                AudioCommandError::Full
            }
            TrySendError::Disconnected(_) => {
                warn!("Critical audio command queue disconnected");
                AudioCommandError::Disconnected
            }
        })
    }

    fn send_cmd(&self, cmd: AudioCommand) -> std::result::Result<(), AudioCommandError> {
        self.normal_tx.try_send(cmd).map_err(|err| match err {
            TrySendError::Full(_) => {
                warn!("Audio command queue full ({COMMAND_CHANNEL_CAPACITY}); dropping command");
                AudioCommandError::Full
            }
            TrySendError::Disconnected(_) => {
                warn!("Audio command queue disconnected");
                AudioCommandError::Disconnected
            }
        })
    }

    pub fn load_and_play(
        &self,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        amplitude: f32,
        muted: bool,
    ) {
        self.load_and_play_with_id(
            None,
            url,
            mime_type,
            user_agent,
            content_length,
            amplitude,
            muted,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load_and_play_with_id(
        &self,
        video_id: Option<String>,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        amplitude: f32,
        muted: bool,
    ) {
        self.gapless_epoch.fetch_add(1, Ordering::AcqRel);
        let _ = self.send_cmd(AudioCommand::LoadAndPlay {
            video_id,
            url,
            mime_type,
            user_agent,
            content_length,
            amplitude,
            muted,
        });
    }

    pub fn load_file_and_play(&self, path: PathBuf, amplitude: f32, muted: bool) {
        self.gapless_epoch.fetch_add(1, Ordering::AcqRel);
        let _ = self.send_cmd(AudioCommand::LoadFileAndPlay {
            path,
            amplitude,
            muted,
        });
    }

    pub fn prefetch(
        &self,
        video_id: String,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
    ) {
        let _ = self.send_cmd(AudioCommand::Prefetch {
            video_id,
            url,
            mime_type,
            user_agent,
            content_length,
        });
    }

    pub fn stage_gapless_next(
        &self,
        token: GaplessToken,
        video_id: String,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
    ) {
        let _ = self.send_cmd(AudioCommand::StageGaplessNext {
            token,
            video_id,
            url,
            mime_type,
            user_agent,
            content_length,
        });
    }

    pub fn stage_gapless_file(&self, token: GaplessToken, video_id: String, path: PathBuf) {
        let _ = self.send_cmd(AudioCommand::StageGaplessFile {
            token,
            video_id,
            path,
        });
    }

    pub fn gapless_epoch(&self) -> (Arc<AtomicU64>, u64) {
        (
            self.gapless_epoch.clone(),
            self.gapless_epoch.load(Ordering::Acquire),
        )
    }

    pub fn clear_gapless_next(&self) {
        self.gapless_epoch.fetch_add(1, Ordering::AcqRel);
        let _ = self.send_cmd(AudioCommand::ClearGaplessNext);
    }

    pub fn take_gapless_transition(&self) -> Option<GaplessTransitionEvent> {
        self.gapless_events
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
    }

    pub fn try_play(&self) -> std::result::Result<(), AudioCommandError> {
        self.send_critical(CriticalAudioCommand::Play)
    }

    pub fn try_pause(&self) -> std::result::Result<(), AudioCommandError> {
        self.send_critical(CriticalAudioCommand::Pause)
    }

    pub fn try_stop(&self) -> std::result::Result<(), AudioCommandError> {
        self.gapless_epoch.fetch_add(1, Ordering::AcqRel);
        self.send_critical(CriticalAudioCommand::Stop)
    }

    pub fn try_set_muted(&self, muted: bool) -> std::result::Result<(), AudioCommandError> {
        self.send_critical(CriticalAudioCommand::SetMuted(muted))
    }

    pub fn try_set_output_device(
        &self,
        device_name: Option<String>,
    ) -> std::result::Result<(), AudioCommandError> {
        self.send_critical(CriticalAudioCommand::SetOutputDevice(device_name))
    }

    pub fn shutdown(&self) -> std::result::Result<(), AudioCommandError> {
        self.send_critical(CriticalAudioCommand::Shutdown)
    }

    pub fn play(&self) {
        let _ = self.try_play();
    }

    pub fn pause(&self) {
        let _ = self.try_pause();
    }

    pub fn stop(&self) {
        let _ = self.try_stop();
    }

    pub fn seek(&self, seconds: f64) {
        self.gapless_epoch.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.latest_controls.lock() {
            guard.seek = Some(seconds.max(0.0));
        }
        let _ = self.wake_tx.try_send(());
    }

    pub fn set_volume(&self, amplitude: f32) {
        if let Ok(mut guard) = self.latest_controls.lock() {
            guard.volume = Some(amplitude.clamp(0.0, 1.5));
        }
        let _ = self.wake_tx.try_send(());
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.try_set_muted(muted);
    }

    pub fn set_speed(&self, speed: f32) {
        let _ = self.send_cmd(AudioCommand::SetSpeed(speed.clamp(0.5, 2.0)));
    }

    pub fn set_equalizer(&self, enabled: bool, bands_db: [f32; 10]) {
        self.dsp.set_equalizer(enabled, bands_db);
    }

    pub fn set_normalize_volume(&self, enabled: bool) {
        self.dsp.set_normalize(enabled);
    }

    pub fn set_skip_silence(&self, enabled: bool) {
        self.dsp.set_skip_silence(enabled);
    }

    pub fn set_crossfade_secs(&self, secs: f32) {
        let _ = self.send_cmd(AudioCommand::SetCrossfadeSecs(secs.clamp(0.0, 12.0)));
    }

    pub fn set_output_device(&self, device_name: Option<String>) {
        let _ = self.try_set_output_device(device_name);
    }

    pub fn tempo(&self) -> Option<f32> {
        self.dsp.tempo()
    }
    pub fn peak(&self) -> f32 {
        self.dsp.peak()
    }
    pub fn visualizer_spectrum(&self) -> [f32; VISUALIZER_BANDS] {
        self.dsp.spectrum_snapshot()
    }

    pub fn status(&self) -> AudioStatus {
        self.status.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

enum OpenResult {
    Prefetch(PrefetchedTrack),
    Ready {
        generation: u64,
        opened: Box<OpenedStream>,
    },
    GaplessReady {
        parent_generation: u64,
        token: GaplessToken,
        video_id: String,
        opened: Box<OpenedStream>,
    },
    Failed {
        generation: u64,
        error: String,
    },
}

enum GaplessOpenJob {
    Network {
        parent_generation: u64,
        token: GaplessToken,
        video_id: String,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        cancel: Arc<AtomicBool>,
    },
    File {
        parent_generation: u64,
        token: GaplessToken,
        video_id: String,
        path: PathBuf,
        cancel: Arc<AtomicBool>,
    },
}

struct SlotState<J> {
    pending: Option<J>,
    closed: bool,
}

/// Single-thread worker with latest-wins slot semantics so rapid skips never spawn unbounded threads.
struct LatestSlotWorker<J: Send + 'static> {
    shared: Arc<(Mutex<SlotState<J>>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl<J: Send + 'static> LatestSlotWorker<J> {
    fn spawn<F>(name: &str, mut handler: F) -> Result<Self>
    where
        F: FnMut(J) + Send + 'static,
    {
        let shared = Arc::new((
            Mutex::new(SlotState {
                pending: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = shared.clone();
        let handle = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let (lock, cvar) = &*worker_shared;
                loop {
                    let job = {
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        loop {
                            if guard.closed {
                                return;
                            }
                            if let Some(j) = guard.pending.take() {
                                break j;
                            }
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                    };
                    handler(job);
                }
            })?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }

    fn submit(&self, job: J) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.pending = Some(job);
            cvar.notify_one();
        }
    }

    fn shutdown(mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            guard.pending = None;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

enum OpenJob {
    Network {
        generation: u64,
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        prefetched: Option<PrefetchedTrack>,
        cancel: Arc<AtomicBool>,
    },
    File {
        generation: u64,
        path: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    #[allow(dead_code)]
    Prefetched {
        generation: u64,
        stream: BufferedHttpStream,
        mime_type: String,
        cancel: Arc<AtomicBool>,
    },
}

struct PrefetchJob {
    video_id: String,
    url: String,
    mime_type: String,
    user_agent: String,
    content_length: Option<u64>,
    cancel: Arc<AtomicBool>,
}

enum CurrentTrackSource {
    Network {
        url: String,
        mime_type: String,
        user_agent: String,
        content_length: Option<u64>,
        stream_template: Option<BufferedHttpStream>,
    },
    File {
        path: PathBuf,
    },
}

#[derive(Debug, Clone)]
struct FadeRamp {
    total_frames: u64,
    elapsed_frames: u64,
    channels: u16,
    last_played_samples: u64,
    fade_in: bool,
}

impl FadeRamp {
    fn new(
        duration: Duration,
        sample_rate: u32,
        channels: u16,
        initial_played_samples: u64,
        fade_in: bool,
    ) -> Self {
        let total_frames =
            ((duration.as_secs_f64() * sample_rate.max(1) as f64).round() as u64).max(1);
        Self {
            total_frames,
            elapsed_frames: 0,
            channels: channels.max(1),
            last_played_samples: initial_played_samples,
            fade_in,
        }
    }

    fn advance_from_samples(&mut self, played_samples: u64, is_paused: bool) {
        if is_paused {
            self.last_played_samples = played_samples;
            return;
        }
        let delta_samples = played_samples.saturating_sub(self.last_played_samples);
        let delta_frames = delta_samples / self.channels as u64;
        if delta_frames > 0 {
            self.elapsed_frames = self
                .elapsed_frames
                .saturating_add(delta_frames)
                .min(self.total_frames);
            // Keep an incomplete interleaved frame for the next tick.
            self.last_played_samples += delta_frames * self.channels as u64;
        }
    }

    fn progress(&self) -> f32 {
        (self.elapsed_frames as f32 / self.total_frames as f32).clamp(0.0, 1.0)
    }

    fn gain(&self) -> f32 {
        let p = self.progress();
        if self.fade_in {
            p
        } else {
            1.0 - p
        }
    }

    fn is_complete(&self) -> bool {
        self.elapsed_frames >= self.total_frames
    }
}

struct OpeningSession {
    generation: u64,
    cancel: Arc<AtomicBool>,
}

impl OpeningSession {
    fn cancel(self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct PlaybackSession {
    #[allow(dead_code)]
    generation: u64,
    control: Arc<DecodeControl>,
}

impl PlaybackSession {
    fn cancel(&self) {
        self.control.cancel();
    }
}

struct SessionCoordinator {
    generation: u64,
    opening: Option<OpeningSession>,
    active: Option<PlaybackSession>,
}

impl SessionCoordinator {
    fn new() -> Self {
        Self {
            generation: 0,
            opening: None,
            active: None,
        }
    }

    fn begin_open(&mut self) -> (u64, Arc<AtomicBool>) {
        self.cancel_opening();
        self.generation += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.opening = Some(OpeningSession {
            generation: self.generation,
            cancel: cancel.clone(),
        });
        (self.generation, cancel)
    }

    fn accept_ready(
        &mut self,
        res_gen: u64,
        control: Arc<DecodeControl>,
    ) -> Option<PlaybackSession> {
        if res_gen != self.generation {
            control.cancel();
            return None;
        }
        if self
            .opening
            .as_ref()
            .is_some_and(|o| o.generation == res_gen)
        {
            // Transfer ownership without setting the cancel flag so the active decoder stays alive.
            self.opening = None;
        }
        Some(PlaybackSession {
            generation: res_gen,
            control,
        })
    }

    fn mark_open_failed(&mut self, res_gen: u64) -> bool {
        if self
            .opening
            .as_ref()
            .is_some_and(|o| o.generation == res_gen)
        {
            self.opening = None;
        }
        res_gen == self.generation
    }

    fn cancel_opening(&mut self) {
        if let Some(opening) = self.opening.take() {
            opening.cancel();
        }
    }

    fn cancel_active(&mut self) {
        if let Some(active) = self.active.take() {
            active.cancel();
        }
    }

    fn bump_generation_and_cancel_all(&mut self) {
        self.cancel_opening();
        self.generation += 1;
        self.cancel_active();
    }
}

struct FadingOutBranch {
    sink: Sink,
    session: Option<PlaybackSession>,
    ramp: FadeRamp,
}

#[inline]
fn effective_volume(amplitude: f32, muted: bool, ramp_gain: f32) -> f32 {
    if muted {
        0.0
    } else {
        (amplitude * ramp_gain).clamp(0.0, 1.5)
    }
}

#[derive(Debug, Clone)]
struct RecoveryBackoff {
    state: AudioDeviceState,
    attempt: usize,
    next_retry_at: Option<Instant>,
}

impl RecoveryBackoff {
    fn new_ready() -> Self {
        Self {
            state: AudioDeviceState::Ready,
            attempt: 0,
            next_retry_at: None,
        }
    }

    fn mark_unavailable(&mut self, now: Instant) {
        self.state = AudioDeviceState::Unavailable;
        self.attempt = 0;
        let delay = Duration::from_millis(RECOVERY_BACKOFF_MS[0]);
        self.next_retry_at = Some(now + delay);
    }

    fn should_retry(&self, now: Instant) -> bool {
        self.next_retry_at.is_some_and(|t| now >= t)
    }

    fn begin_recover(&mut self) {
        self.state = AudioDeviceState::Recovering;
    }

    fn mark_ready(&mut self) {
        self.state = AudioDeviceState::Ready;
        self.attempt = 0;
        self.next_retry_at = None;
    }

    fn mark_failed(&mut self, now: Instant) {
        self.state = AudioDeviceState::Unavailable;
        self.attempt = (self.attempt + 1).min(RECOVERY_BACKOFF_MS.len() - 1);
        let delay = Duration::from_millis(RECOVERY_BACKOFF_MS[self.attempt]);
        self.next_retry_at = Some(now + delay);
    }
}

fn is_output_healthy(active: &ActiveOutput, desired_device: Option<&str>) -> bool {
    if Sink::try_new(&active.handle).is_err() {
        return false;
    }
    let host = rodio::cpal::default_host();
    match desired_device {
        Some(target) => {
            let Ok(mut devs) = host.output_devices() else {
                return false;
            };
            let Some(dev) = devs.find(|d| d.name().ok().as_deref() == Some(target)) else {
                return false;
            };
            match &active.device_fingerprint {
                Some(fp) => {
                    device_fingerprint_for(&dev, Some(target)).as_deref() == Some(fp.as_str())
                }
                None => true,
            }
        }
        None => {
            let current_default_dev = host.default_output_device();
            let current_default = current_default_dev.as_ref().and_then(|d| d.name().ok());
            match (&active.device_name, &current_default) {
                (Some(active_name), Some(def_name)) if active_name == def_name => {
                    match (&active.device_fingerprint, &current_default_dev) {
                        (Some(fp), Some(dev)) => {
                            device_fingerprint_for(dev, Some(def_name.as_str())).as_deref()
                                == Some(fp.as_str())
                        }
                        _ => true,
                    }
                }
                (None, None) => true,
                _ => false,
            }
        }
    }
}

fn cancel_token(slot: &mut Option<Arc<AtomicBool>>) {
    if let Some(tok) = slot.take() {
        tok.store(true, Ordering::Release);
    }
}

fn submit_reopen_track(
    source: &CurrentTrackSource,
    open_worker: &LatestSlotWorker<OpenJob>,
    sessions: &mut SessionCoordinator,
) {
    let (generation, cancel) = sessions.begin_open();
    match source {
        CurrentTrackSource::Network {
            url,
            mime_type,
            user_agent,
            content_length,
            stream_template,
        } => {
            if let Some(tpl) = stream_template {
                open_worker.submit(OpenJob::Prefetched {
                    generation,
                    stream: tpl.clone_at_start(),
                    mime_type: mime_type.clone(),
                    cancel,
                });
            } else {
                open_worker.submit(OpenJob::Network {
                    generation,
                    url: url.clone(),
                    mime_type: mime_type.clone(),
                    user_agent: user_agent.clone(),
                    content_length: *content_length,
                    prefetched: None,
                    cancel,
                });
            }
        }
        CurrentTrackSource::File { path } => {
            open_worker.submit(OpenJob::File {
                generation,
                path: path.clone(),
                cancel,
            });
        }
    }
}

fn clear_gapless_stage(
    active_gapless_cancel: &mut Option<Arc<AtomicBool>>,
    active_gapless_slot: &Option<GaplessSlot>,
) {
    cancel_token(active_gapless_cancel);
    if let Some(ref slot) = active_gapless_slot {
        slot.clear();
    }
}

fn audio_thread_main(
    critical_rx: Receiver<CriticalAudioCommand>,
    normal_rx: Receiver<AudioCommand>,
    wake_rx: Receiver<()>,
    latest_controls: Arc<Mutex<LatestAudioControls>>,
    status: Arc<Mutex<AudioStatus>>,
    gapless_events: Arc<Mutex<VecDeque<GaplessTransitionEvent>>>,
    dsp: SharedDsp,
) {
    let mut desired_device: Option<String> = None;
    let mut recovery = RecoveryBackoff::new_ready();
    let mut output: Option<ActiveOutput> = match open_output_stream_validated(None) {
        Ok(out) => {
            if let Ok(mut s) = status.lock() {
                s.device_state = AudioDeviceState::Ready;
                s.active_device = out.device_name.clone();
            }
            Some(out)
        }
        Err(e) => {
            error!("Failed to initialize audio output device: {e}");
            recovery.mark_unavailable(Instant::now());
            if let Ok(mut s) = status.lock() {
                s.device_state = AudioDeviceState::Unavailable;
                s.last_error = Some(format!("Audio device error: {e}"));
                s.last_error_kind = Some(AudioErrorKind::DeviceUnavailable);
            }
            None
        }
    };

    let (open_tx, open_rx) = channel::unbounded::<OpenResult>();
    let open_tx_worker = open_tx.clone();
    let open_worker = match LatestSlotWorker::spawn("ytmd-stream-open-worker", move |job| {
        let (generation, res) = match job {
            OpenJob::Network {
                generation,
                url,
                mime_type,
                user_agent,
                content_length,
                prefetched,
                cancel,
            } => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let res = if let Some(pf) = prefetched {
                    info!("Using prefetched audio stream for instant start");
                    let pf_cancel = pf.cancel.clone();
                    match open_decode_prefetched(pf.stream, pf.mime_type, cancel.clone()) {
                        Ok(opened) => Ok(opened),
                        Err(pf_err) => {
                            if cancel.load(Ordering::Acquire) {
                                return;
                            }
                            warn!("Prefetched stream failed to probe ({pf_err:#}); falling back to fresh URL");
                            pf_cancel.store(true, Ordering::Release);
                            open_decode_session_cancellable(
                                url,
                                mime_type,
                                user_agent,
                                content_length,
                                cancel.clone(),
                            )
                        }
                    }
                } else {
                    open_decode_session_cancellable(
                        url,
                        mime_type,
                        user_agent,
                        content_length,
                        cancel.clone(),
                    )
                };
                if cancel.load(Ordering::Acquire) {
                    if let Ok(opened) = res {
                        opened.control.cancel();
                    }
                    return;
                }
                (generation, res)
            }
            OpenJob::File {
                generation,
                path,
                cancel,
            } => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let res = open_decode_file_cancellable(path, cancel.clone());
                if cancel.load(Ordering::Acquire) {
                    if let Ok(opened) = res {
                        opened.control.cancel();
                    }
                    return;
                }
                (generation, res)
            }
            OpenJob::Prefetched {
                generation,
                stream,
                mime_type,
                cancel,
            } => {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let res = open_decode_prefetched(stream, mime_type, cancel.clone());
                if cancel.load(Ordering::Acquire) {
                    if let Ok(opened) = res {
                        opened.control.cancel();
                    }
                    return;
                }
                (generation, res)
            }
        };

        let msg = match res {
            Ok(opened) => OpenResult::Ready {
                generation,
                opened: Box::new(opened),
            },
            Err(e) => OpenResult::Failed {
                generation,
                error: format!("{e:#}"),
            },
        };
        if open_tx_worker.send(msg).is_err() {
            warn!("Failed to deliver open result to audio supervisor");
        }
    }) {
        Ok(w) => w,
        Err(e) => {
            error!("Failed to spawn audio open worker: {e}");
            return;
        }
    };

    let prefetch_tx = open_tx.clone();
    let prefetch_worker =
        match LatestSlotWorker::spawn("ytmd-prefetch-open-worker", move |job: PrefetchJob| {
            if job.cancel.load(Ordering::Acquire) {
                return;
            }
            match BufferedHttpStream::open_url(
                job.url,
                job.user_agent,
                job.content_length,
                job.cancel.clone(),
            ) {
                Ok(stream) => {
                    if job.cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let result = OpenResult::Prefetch(PrefetchedTrack {
                        video_id: job.video_id,
                        mime_type: job.mime_type,
                        stream,
                        cancel: job.cancel.clone(),
                    });
                    if prefetch_tx.send(result).is_err() {
                        job.cancel.store(true, Ordering::Release);
                    }
                }
                Err(err) => warn!(%err, "Prefetch failed"),
            }
        }) {
            Ok(w) => w,
            Err(e) => {
                open_worker.shutdown();
                error!("Failed to spawn audio prefetch worker: {e}");
                return;
            }
        };

    let gapless_open_tx = open_tx;
    let gapless_worker =
        match LatestSlotWorker::spawn("ytmd-gapless-open-worker", move |job: GaplessOpenJob| {
            let (parent_generation, token, video_id, res) = match job {
                GaplessOpenJob::Network {
                    parent_generation,
                    token,
                    video_id,
                    url,
                    mime_type,
                    user_agent,
                    content_length,
                    cancel,
                } => {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let res = open_decode_session_cancellable(
                        url,
                        mime_type,
                        user_agent,
                        content_length,
                        cancel.clone(),
                    );
                    if cancel.load(Ordering::Acquire) {
                        if let Ok(opened) = res {
                            opened.control.cancel();
                        }
                        return;
                    }
                    (parent_generation, token, video_id, res)
                }
                GaplessOpenJob::File {
                    parent_generation,
                    token,
                    video_id,
                    path,
                    cancel,
                } => {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let res = open_decode_file_cancellable(path, cancel.clone());
                    if cancel.load(Ordering::Acquire) {
                        if let Ok(opened) = res {
                            opened.control.cancel();
                        }
                        return;
                    }
                    (parent_generation, token, video_id, res)
                }
            };
            match res {
                Ok(opened) => {
                    if gapless_open_tx
                        .send(OpenResult::GaplessReady {
                            parent_generation,
                            token,
                            video_id,
                            opened: Box::new(opened),
                        })
                        .is_err()
                    {
                        warn!("Failed to deliver gapless-ready session");
                    }
                }
                Err(err) => warn!(%err, "Gapless stage open failed"),
            }
        }) {
            Ok(w) => w,
            Err(e) => {
                open_worker.shutdown();
                prefetch_worker.shutdown();
                error!("Failed to spawn audio gapless worker: {e}");
                return;
            }
        };

    let (gapless_trans_tx, gapless_trans_rx) = channel::bounded::<GaplessTransition>(4);
    let mut active_gapless_slot: Option<GaplessSlot> = None;
    let mut active_gapless_cancel: Option<Arc<AtomicBool>> = None;

    let mut sink: Option<Sink> = None;
    let mut sessions = SessionCoordinator::new();
    let mut fading_out: Option<FadingOutBranch> = None;
    let mut fade_in: Option<FadeRamp> = None;
    let mut prefetched: Option<PrefetchedTrack> = None;
    let mut current_track: Option<CurrentTrackSource> = None;
    let mut current_amplitude: f32 = 0.8;
    let mut current_muted: bool = false;
    let mut current_speed: f32 = 1.0;
    let mut crossfade_secs: f32 = 0.0;
    let mut track_loaded = false;
    let mut pending_pause = false;
    let mut pending_seek: Option<f64> = None;
    let mut finished_emitted = false;

    let mut pending_critical: Option<CriticalAudioCommand> = None;
    let mut pending_cmd: Option<AudioCommand> = None;
    let mut pending_open: Option<OpenResult> = None;
    let mut active_prefetch_cancel: Option<Arc<AtomicBool>> = None;
    let mut last_health_check = Instant::now();
    let mut shutdown_requested = false;

    loop {
        while let Some(crit) = pending_critical
            .take()
            .or_else(|| critical_rx.try_recv().ok())
        {
            match crit {
                CriticalAudioCommand::Play => {
                    pending_pause = false;
                    if let Some(ref branch) = fading_out {
                        branch.sink.set_volume(effective_volume(
                            current_amplitude,
                            current_muted,
                            branch.ramp.gain(),
                        ));
                        branch.sink.play();
                    }
                    if let Some(ref s) = sink {
                        let ramp_gain = fade_in.as_ref().map(|r| r.gain()).unwrap_or(1.0);
                        s.set_volume(effective_volume(
                            current_amplitude,
                            current_muted,
                            ramp_gain,
                        ));
                        s.play();
                    }
                }
                CriticalAudioCommand::Pause => {
                    pending_pause = true;
                    if let Some(ref branch) = fading_out {
                        branch.sink.pause();
                    }
                    if let Some(ref s) = sink {
                        s.pause();
                    }
                    dsp.clear_spectrum();
                }
                CriticalAudioCommand::Stop => {
                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }
                    cancel_token(&mut active_prefetch_cancel);
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    active_gapless_slot = None;
                    sessions.bump_generation_and_cancel_all();
                    current_track = None;
                    pending_seek = None;
                    pending_pause = false;
                    if let Some(old_fade) = fading_out.take() {
                        if let Some(s) = old_fade.session {
                            s.cancel();
                        }
                        old_fade.sink.stop();
                    }
                    fade_in = None;
                    if let Some(old) = sink.take() {
                        old.stop();
                    }
                    dsp.clear_spectrum();
                    track_loaded = false;
                    finished_emitted = false;
                    if let Ok(mut s) = status.lock() {
                        s.has_track = false;
                        s.is_playing = false;
                        s.is_finished = false;
                        s.position_secs = 0.0;
                    }
                }
                CriticalAudioCommand::SetMuted(muted) => {
                    current_muted = muted;
                    if let Some(ref branch) = fading_out {
                        branch.sink.set_volume(effective_volume(
                            current_amplitude,
                            current_muted,
                            branch.ramp.gain(),
                        ));
                    }
                    if let Some(ref s) = sink {
                        let ramp_gain = fade_in.as_ref().map(|r| r.gain()).unwrap_or(1.0);
                        s.set_volume(effective_volume(
                            current_amplitude,
                            current_muted,
                            ramp_gain,
                        ));
                    }
                }
                CriticalAudioCommand::SetOutputDevice(dev_name) => {
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    active_gapless_slot = None;
                    desired_device = dev_name.filter(|s| !s.trim().is_empty());
                    match open_output_stream_validated(desired_device.as_deref()) {
                        Ok(new_output) => {
                            let new_name = new_output.device_name.clone();
                            let was_paused = pending_pause
                                || sink.as_ref().map(|s| s.is_paused()).unwrap_or(false);
                            let resume_pos = sessions
                                .active
                                .as_ref()
                                .map(|s| s.control.position_secs())
                                .or(pending_seek);

                            if let Some(old_fade) = fading_out.take() {
                                if let Some(s) = old_fade.session {
                                    s.cancel();
                                }
                                old_fade.sink.stop();
                            }
                            fade_in = None;

                            if track_loaded || sessions.active.is_some() {
                                sessions.cancel_active();
                                if let Some(old_sink) = sink.take() {
                                    old_sink.stop();
                                }
                                output = Some(new_output);
                                recovery.mark_ready();

                                if let Some(ref src) = current_track {
                                    pending_seek = resume_pos;
                                    pending_pause = was_paused;
                                    track_loaded = false;
                                    finished_emitted = false;
                                    submit_reopen_track(src, &open_worker, &mut sessions);
                                }
                            } else {
                                output = Some(new_output);
                                recovery.mark_ready();
                            }

                            if let Ok(mut s) = status.lock() {
                                s.device_state = AudioDeviceState::Ready;
                                s.active_device = new_name;
                                s.last_error = None;
                                s.last_error_kind = None;
                            }
                        }
                        Err(e) => {
                            error!("Failed to switch audio output device: {e}");
                            if output.is_none() {
                                recovery.mark_unavailable(Instant::now());
                            }
                            if let Ok(mut s) = status.lock() {
                                s.last_error = Some(format!("Audio device switch failed: {e}"));
                                s.last_error_kind = Some(AudioErrorKind::DeviceUnavailable);
                            }
                        }
                    }
                }
                CriticalAudioCommand::Shutdown => {
                    shutdown_requested = true;
                    break;
                }
            }
        }

        if shutdown_requested {
            cancel_token(&mut active_prefetch_cancel);
            clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
            sessions.bump_generation_and_cancel_all();
            if let Some(old) = prefetched.take() {
                old.cancel.store(true, Ordering::Release);
            }
            if let Some(old_fade) = fading_out.take() {
                if let Some(s) = old_fade.session {
                    s.cancel();
                }
                old_fade.sink.stop();
            }
            if let Some(old_sink) = sink.take() {
                old_sink.stop();
            }
            open_worker.shutdown();
            prefetch_worker.shutdown();
            gapless_worker.shutdown();
            break;
        }

        if let Ok(mut guard) = latest_controls.lock() {
            if let Some(amp) = guard.volume.take() {
                current_amplitude = amp;
                if let Some(ref branch) = fading_out {
                    branch.sink.set_volume(effective_volume(
                        current_amplitude,
                        current_muted,
                        branch.ramp.gain(),
                    ));
                }
                if let Some(ref s) = sink {
                    let ramp_gain = fade_in.as_ref().map(|r| r.gain()).unwrap_or(1.0);
                    s.set_volume(effective_volume(
                        current_amplitude,
                        current_muted,
                        ramp_gain,
                    ));
                }
            }
            if let Some(secs) = guard.seek.take() {
                clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                if let Some(ref session) = sessions.active {
                    session.control.request_seek(secs);
                } else {
                    pending_seek = Some(secs);
                }
            }
        }

        let mut normal_budget = 8usize;
        while normal_budget > 0 {
            let Some(cmd) = pending_cmd.take().or_else(|| normal_rx.try_recv().ok()) else {
                break;
            };
            normal_budget -= 1;
            match cmd {
                AudioCommand::LoadAndPlay {
                    video_id,
                    url,
                    mime_type,
                    user_agent,
                    content_length,
                    amplitude,
                    muted,
                } => {
                    cancel_token(&mut active_prefetch_cancel);
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    active_gapless_slot = None;
                    let (this_gen, cancel) = sessions.begin_open();
                    pending_pause = false;
                    pending_seek = None;
                    current_amplitude = amplitude;
                    current_muted = muted;

                    if let Some(old_fade) = fading_out.take() {
                        if let Some(s) = old_fade.session {
                            s.cancel();
                        }
                        old_fade.sink.stop();
                    }
                    fade_in = None;

                    if crossfade_secs > 0.05 && track_loaded && output.is_some() {
                        if let Some(old_sink) = sink.take() {
                            let old_session = sessions.active.take();
                            let (sr, ch, played) = old_session
                                .as_ref()
                                .map(|s| {
                                    (
                                        s.control.sample_rate,
                                        s.control.channels,
                                        s.control.played_samples.load(Ordering::Relaxed),
                                    )
                                })
                                .unwrap_or((48_000, 2, 0));
                            let ramp = FadeRamp::new(
                                Duration::from_secs_f32(crossfade_secs),
                                sr,
                                ch,
                                played,
                                false,
                            );
                            old_sink.set_volume(effective_volume(
                                current_amplitude,
                                current_muted,
                                ramp.gain(),
                            ));
                            fading_out = Some(FadingOutBranch {
                                sink: old_sink,
                                session: old_session,
                                ramp,
                            });
                        }
                    } else {
                        sessions.cancel_active();
                        if let Some(old_sink) = sink.take() {
                            old_sink.stop();
                        }
                    }

                    dsp.clear_spectrum();
                    track_loaded = false;
                    finished_emitted = false;
                    current_track = Some(CurrentTrackSource::Network {
                        url: url.clone(),
                        mime_type: mime_type.clone(),
                        user_agent: user_agent.clone(),
                        content_length,
                        stream_template: None,
                    });

                    if let Ok(mut s) = status.lock() {
                        s.last_error = None;
                        s.last_error_kind = None;
                        s.has_track = false;
                        s.is_playing = false;
                        s.is_finished = false;
                        s.position_secs = 0.0;
                    }

                    let matched_prefetch = match (&video_id, &prefetched) {
                        (Some(vid), Some(pf)) if &pf.video_id == vid => {
                            let pf = prefetched.take().unwrap();
                            if pf.stream.has_error() {
                                warn!(video_id = %vid, "Discarding prefetched stream that encountered an error");
                                pf.cancel.store(true, Ordering::Release);
                                None
                            } else {
                                Some(pf)
                            }
                        }
                        _ => None,
                    };

                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }

                    open_worker.submit(OpenJob::Network {
                        generation: this_gen,
                        url,
                        mime_type,
                        user_agent,
                        content_length,
                        prefetched: matched_prefetch,
                        cancel,
                    });
                }
                AudioCommand::LoadFileAndPlay {
                    path,
                    amplitude,
                    muted,
                } => {
                    cancel_token(&mut active_prefetch_cancel);
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    active_gapless_slot = None;
                    let (this_gen, cancel) = sessions.begin_open();
                    pending_pause = false;
                    pending_seek = None;
                    current_amplitude = amplitude;
                    current_muted = muted;

                    if let Some(old_fade) = fading_out.take() {
                        if let Some(s) = old_fade.session {
                            s.cancel();
                        }
                        old_fade.sink.stop();
                    }
                    fade_in = None;

                    if crossfade_secs > 0.05 && track_loaded && output.is_some() {
                        if let Some(old_sink) = sink.take() {
                            let old_session = sessions.active.take();
                            let (sr, ch, played) = old_session
                                .as_ref()
                                .map(|s| {
                                    (
                                        s.control.sample_rate,
                                        s.control.channels,
                                        s.control.played_samples.load(Ordering::Relaxed),
                                    )
                                })
                                .unwrap_or((48_000, 2, 0));
                            let ramp = FadeRamp::new(
                                Duration::from_secs_f32(crossfade_secs),
                                sr,
                                ch,
                                played,
                                false,
                            );
                            old_sink.set_volume(effective_volume(
                                current_amplitude,
                                current_muted,
                                ramp.gain(),
                            ));
                            fading_out = Some(FadingOutBranch {
                                sink: old_sink,
                                session: old_session,
                                ramp,
                            });
                        }
                    } else {
                        sessions.cancel_active();
                        if let Some(old_sink) = sink.take() {
                            old_sink.stop();
                        }
                    }

                    dsp.clear_spectrum();
                    track_loaded = false;
                    finished_emitted = false;
                    current_track = Some(CurrentTrackSource::File { path: path.clone() });

                    if let Ok(mut s) = status.lock() {
                        s.last_error = None;
                        s.last_error_kind = None;
                        s.has_track = false;
                        s.is_playing = false;
                        s.is_finished = false;
                        s.position_secs = 0.0;
                    }

                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }

                    open_worker.submit(OpenJob::File {
                        generation: this_gen,
                        path,
                        cancel,
                    });
                }
                AudioCommand::Prefetch {
                    video_id,
                    url,
                    mime_type,
                    user_agent,
                    content_length,
                } => {
                    if content_length
                        .map(|len| len > 6 * 1024 * 1024)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    if let Some(old) = prefetched.take() {
                        if old.video_id == video_id && !old.stream.has_error() {
                            prefetched = Some(old);
                            continue;
                        }
                        old.cancel.store(true, Ordering::Release);
                    }
                    cancel_token(&mut active_prefetch_cancel);
                    let cancel = Arc::new(AtomicBool::new(false));
                    active_prefetch_cancel = Some(cancel.clone());
                    prefetch_worker.submit(PrefetchJob {
                        video_id,
                        url,
                        mime_type,
                        user_agent,
                        content_length,
                        cancel,
                    });
                }
                AudioCommand::StageGaplessNext {
                    token,
                    video_id,
                    url,
                    mime_type,
                    user_agent,
                    content_length,
                } => {
                    if !token.is_current()
                        || token.generation != sessions.generation
                        || crossfade_secs > 0.05
                        || !track_loaded
                        || active_gapless_slot.is_none()
                    {
                        continue;
                    }
                    cancel_token(&mut active_gapless_cancel);
                    let cancel = Arc::new(AtomicBool::new(false));
                    active_gapless_cancel = Some(cancel.clone());
                    gapless_worker.submit(GaplessOpenJob::Network {
                        parent_generation: sessions.generation,
                        token,
                        video_id,
                        url,
                        mime_type,
                        user_agent,
                        content_length,
                        cancel,
                    });
                }
                AudioCommand::StageGaplessFile {
                    token,
                    video_id,
                    path,
                } => {
                    if !token.is_current()
                        || token.generation != sessions.generation
                        || crossfade_secs > 0.05
                        || !track_loaded
                        || active_gapless_slot.is_none()
                    {
                        continue;
                    }
                    cancel_token(&mut active_gapless_cancel);
                    let cancel = Arc::new(AtomicBool::new(false));
                    active_gapless_cancel = Some(cancel.clone());
                    gapless_worker.submit(GaplessOpenJob::File {
                        parent_generation: sessions.generation,
                        token,
                        video_id,
                        path,
                        cancel,
                    });
                }
                AudioCommand::ClearGaplessNext => {
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                }
                AudioCommand::SetSpeed(speed) => {
                    current_speed = speed.clamp(0.5, 2.0);
                    if let Some(ref s) = sink {
                        s.set_speed(current_speed);
                    }
                }
                AudioCommand::SetCrossfadeSecs(secs) => {
                    crossfade_secs = secs.clamp(0.0, 12.0);
                    if crossfade_secs > 0.05 {
                        clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    }
                }
            }
        }

        // Check device health periodically or attempt recovery if unavailable
        let now = Instant::now();
        if let Some(ref active_out) = output {
            if now.duration_since(last_health_check) >= DEVICE_HEALTH_INTERVAL {
                last_health_check = now;
                if !is_output_healthy(active_out, desired_device.as_deref()) {
                    warn!(
                        device = active_out.device_name.as_deref().unwrap_or("default"),
                        "Active audio output device disconnected or changed"
                    );
                    if track_loaded {
                        let resume_pos = sessions
                            .active
                            .as_ref()
                            .map(|s| s.control.position_secs())
                            .or(pending_seek);
                        pending_seek = resume_pos;
                        // Never unexpectedly play through speakers when headphones disconnect
                        pending_pause = true;
                    }
                    if let Some(old_fade) = fading_out.take() {
                        if let Some(s) = old_fade.session {
                            s.cancel();
                        }
                        old_fade.sink.stop();
                    }
                    fade_in = None;
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    active_gapless_slot = None;
                    sessions.cancel_active();
                    if let Some(old_sink) = sink.take() {
                        old_sink.stop();
                    }
                    track_loaded = false;
                    output = None;
                    recovery.mark_unavailable(now);
                    if let Ok(mut s) = status.lock() {
                        s.device_state = AudioDeviceState::Unavailable;
                        s.active_device = None;
                        s.is_playing = false;
                        s.last_error = Some("Audio output device disconnected".to_string());
                        s.last_error_kind = Some(AudioErrorKind::DeviceUnavailable);
                    }
                }
            }
        } else if recovery.should_retry(now) {
            recovery.begin_recover();
            if let Ok(mut s) = status.lock() {
                s.device_state = AudioDeviceState::Recovering;
            }
            match open_output_stream_validated(desired_device.as_deref()) {
                Ok(new_out) => {
                    let new_name = new_out.device_name.clone();
                    output = Some(new_out);
                    recovery.mark_ready();
                    if let Ok(mut s) = status.lock() {
                        s.device_state = AudioDeviceState::Ready;
                        s.active_device = new_name;
                        s.last_error = None;
                        s.last_error_kind = None;
                    }
                    if let Some(ref src) = current_track {
                        if !finished_emitted {
                            submit_reopen_track(src, &open_worker, &mut sessions);
                        }
                    }
                }
                Err(_) => {
                    recovery.mark_failed(now);
                    if let Ok(mut s) = status.lock() {
                        s.device_state = AudioDeviceState::Unavailable;
                    }
                }
            }
        }

        while let Some(res) = pending_open.take().or_else(|| open_rx.try_recv().ok()) {
            match res {
                OpenResult::Prefetch(track) => {
                    if active_prefetch_cancel
                        .as_ref()
                        .is_some_and(|token| Arc::ptr_eq(token, &track.cancel))
                    {
                        active_prefetch_cancel = None;
                        prefetched = Some(track);
                    } else {
                        track.cancel.store(true, Ordering::Release);
                    }
                }
                OpenResult::Ready {
                    generation: res_gen,
                    opened,
                } => {
                    let opened = *opened;
                    let Some(new_session) = sessions.accept_ready(res_gen, opened.control) else {
                        continue;
                    };
                    if let Some(CurrentTrackSource::Network {
                        stream_template: ref mut slot,
                        ..
                    }) = current_track
                    {
                        *slot = opened.stream_template.as_ref().map(|t| t.clone_at_start());
                    }

                    let Some(ref active_out) = output else {
                        new_session.cancel();
                        if let Ok(mut s) = status.lock() {
                            s.last_error = Some("No audio output device available".to_string());
                            s.last_error_kind = Some(AudioErrorKind::DeviceUnavailable);
                        }
                        continue;
                    };

                    match Sink::try_new(&active_out.handle) {
                        Ok(new_sink) => {
                            if crossfade_secs > 0.05 && fading_out.is_some() {
                                let ramp = FadeRamp::new(
                                    Duration::from_secs_f32(crossfade_secs),
                                    new_session.control.sample_rate,
                                    new_session.control.channels,
                                    0,
                                    true,
                                );
                                new_sink.set_volume(effective_volume(
                                    current_amplitude,
                                    current_muted,
                                    ramp.gain(),
                                ));
                                fade_in = Some(ramp);
                            } else {
                                new_sink.set_volume(effective_volume(
                                    current_amplitude,
                                    current_muted,
                                    1.0,
                                ));
                                fade_in = None;
                            }
                            new_sink.set_speed(current_speed);
                            let gapless_slot = GaplessSlot::new();
                            let gapless_source = GaplessChainSource::new(
                                opened.source,
                                gapless_slot.clone(),
                                Some(gapless_trans_tx.clone()),
                            );
                            let dsp_source = gapless_source.with_dsp(dsp.clone());
                            if let Some(pos) = pending_seek.take() {
                                new_session.control.request_seek(pos);
                            }
                            if pending_pause {
                                new_sink.pause();
                            }
                            new_sink.append(dsp_source);
                            if !pending_pause {
                                new_sink.play();
                            }
                            sink = Some(new_sink);
                            active_gapless_slot = Some(gapless_slot);
                            sessions.active = Some(new_session);
                            track_loaded = true;
                            finished_emitted = false;
                            if let Ok(mut s) = status.lock() {
                                s.last_error = None;
                                s.last_error_kind = None;
                                s.has_track = true;
                                s.is_playing = !pending_pause;
                                s.is_finished = false;
                                s.position_secs = 0.0;
                            }
                            info!("Started native symphonia+rodio+DSP audio playback");
                        }
                        Err(e) => {
                            new_session.cancel();
                            error!("Failed to create audio Sink: {e}");
                            if let Ok(mut s) = status.lock() {
                                s.last_error_kind = Some(AudioErrorKind::DeviceUnavailable);
                                s.last_error = Some(e.to_string());
                            }
                        }
                    }
                }
                OpenResult::GaplessReady {
                    parent_generation,
                    token,
                    video_id,
                    opened,
                } => {
                    let opened = *opened;
                    let compatible = token.is_current()
                        && parent_generation == sessions.generation
                        && crossfade_secs <= 0.05
                        && sessions.active.as_ref().is_some_and(|active| {
                            active.control.sample_rate == opened.control.sample_rate
                                && active.control.channels == opened.control.channels
                        });
                    if let (true, Some(ref slot)) = (compatible, &active_gapless_slot) {
                        if active_gapless_cancel
                            .as_ref()
                            .is_some_and(|tok| Arc::ptr_eq(tok, &opened.control.cancel))
                        {
                            active_gapless_cancel = None;
                        }
                        slot.stage(GaplessQueued {
                            generation: parent_generation,
                            token,
                            video_id,
                            source: opened.source,
                            control: opened.control,
                        });
                    } else {
                        opened.control.cancel();
                    }
                }
                OpenResult::Failed {
                    generation: res_gen,
                    error: err_msg,
                } => {
                    if !sessions.mark_open_failed(res_gen) {
                        continue;
                    }
                    error!("Failed to open audio decode session: {err_msg}");
                    if let Ok(mut s) = status.lock() {
                        s.last_error_kind = Some(classify_error_kind(&err_msg));
                        s.last_error = Some(err_msg);
                    }
                }
            }
        }

        if let Some(ref mut branch) = fading_out {
            let is_paused = pending_pause || branch.sink.is_paused();
            if let Some(ref s) = branch.session {
                let played = s.control.played_samples.load(Ordering::Relaxed);
                branch.ramp.advance_from_samples(played, is_paused);
            }
            if branch.ramp.is_complete() || branch.sink.empty() {
                if let Some(finished_branch) = fading_out.take() {
                    if let Some(s) = finished_branch.session {
                        s.cancel();
                    }
                    finished_branch.sink.stop();
                }
            } else {
                branch.sink.set_volume(effective_volume(
                    current_amplitude,
                    current_muted,
                    branch.ramp.gain(),
                ));
            }
        }

        if let Some(ref mut ramp) = fade_in {
            while let Ok(trans) = gapless_trans_rx.try_recv() {
                if trans.generation != sessions.generation {
                    trans.control.cancel();
                    continue;
                }
                sessions.active = Some(PlaybackSession {
                    generation: trans.generation,
                    control: trans.control,
                });
                finished_emitted = false;
                if let Ok(mut s) = status.lock() {
                    s.position_secs = 0.0;
                    s.is_finished = false;
                    s.has_track = true;
                    s.is_playing = !pending_pause;
                    s.last_error = None;
                    s.last_error_kind = None;
                }
                if let Ok(mut q) = gapless_events.lock() {
                    q.push_back(GaplessTransitionEvent {
                        generation: trans.generation,
                        token: trans.token,
                        video_id: trans.video_id,
                    });
                }
            }

            if let Some(ref active_sink) = sink {
                let is_paused = pending_pause || active_sink.is_paused();
                if let Some(ref s) = sessions.active {
                    let played = s.control.played_samples.load(Ordering::Relaxed);
                    ramp.advance_from_samples(played, is_paused);
                }
                active_sink.set_volume(effective_volume(
                    current_amplitude,
                    current_muted,
                    ramp.gain(),
                ));
                if ramp.is_complete() {
                    fade_in = None;
                }
            } else {
                fade_in = None;
            }
        }

        while let Ok(trans) = gapless_trans_rx.try_recv() {
            if trans.generation != sessions.generation {
                trans.control.cancel();
                continue;
            }
            sessions.active = Some(PlaybackSession {
                generation: trans.generation,
                control: trans.control,
            });
            finished_emitted = false;
            if let Ok(mut s) = status.lock() {
                s.position_secs = 0.0;
                s.is_finished = false;
                s.has_track = true;
                s.is_playing = !pending_pause;
                s.last_error = None;
                s.last_error_kind = None;
            }
            if let Ok(mut q) = gapless_events.lock() {
                q.push_back(GaplessTransitionEvent {
                    generation: trans.generation,
                    token: trans.token,
                    video_id: trans.video_id,
                });
            }
        }

        if let Some(ref active_sink) = sink {
            let is_empty = active_sink.empty();
            let is_paused = active_sink.is_paused();
            let active_ctrl = sessions.active.as_ref().map(|s| &s.control);
            let pos = active_ctrl
                .map(|c| c.position_secs())
                .unwrap_or_else(|| active_sink.get_pos().as_secs_f64());
            let reached_eof = active_ctrl.map(|c| c.is_eof()).unwrap_or(false);
            let err = active_ctrl.and_then(|c| c.last_error());
            let underruns = active_ctrl.map(|c| c.underrun_samples()).unwrap_or(0);

            if let Ok(mut s) = status.lock() {
                s.generation = sessions.generation;
                s.position_secs = pos;
                s.has_track = track_loaded;
                s.is_playing = track_loaded && !is_empty && !is_paused;
                s.underrun_samples = underruns;
                if track_loaded && is_empty && !finished_emitted {
                    if reached_eof {
                        s.is_finished = true;
                        finished_emitted = true;
                    } else if let Some(err_msg) = err {
                        s.last_error_kind = Some(classify_error_kind(&err_msg));
                        s.last_error = Some(err_msg);
                        finished_emitted = true;
                    }
                }
            }
        } else if let Ok(mut s) = status.lock() {
            s.generation = sessions.generation;
        }

        let wait = if fading_out.is_some() || fade_in.is_some() {
            16
        } else if sink.is_some() && !pending_pause {
            50
        } else if output.is_none() {
            100
        } else {
            500
        };
        channel::select_biased! {
            recv(critical_rx) -> crit => match crit {
                Ok(crit) => pending_critical = Some(crit),
                Err(_) => {
                    cancel_token(&mut active_prefetch_cancel);
                    clear_gapless_stage(&mut active_gapless_cancel, &active_gapless_slot);
                    sessions.bump_generation_and_cancel_all();
                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }
                    if let Some(old_fade) = fading_out.take() {
                        if let Some(s) = old_fade.session {
                            s.cancel();
                        }
                        old_fade.sink.stop();
                    }
                    if let Some(old_sink) = sink.take() {
                        old_sink.stop();
                    }
                    open_worker.shutdown();
                    prefetch_worker.shutdown();
                    gapless_worker.shutdown();
                    break;
                }
            },
            recv(wake_rx) -> _ => {}
            recv(gapless_trans_rx) -> trans => {
                if let Ok(trans) = trans {
                    if trans.generation != sessions.generation {
                        trans.control.cancel();
                    } else {
                        sessions.active = Some(PlaybackSession {
                            generation: trans.generation,
                            control: trans.control,
                        });
                        finished_emitted = false;
                        if let Ok(mut s) = status.lock() {
                            s.position_secs = 0.0;
                            s.is_finished = false;
                            s.has_track = true;
                            s.is_playing = !pending_pause;
                            s.last_error = None;
                            s.last_error_kind = None;
                        }
                        if let Ok(mut q) = gapless_events.lock() {
                            q.push_back(GaplessTransitionEvent {
                                generation: trans.generation,
                                token: trans.token, video_id: trans.video_id,
                            });
                        }
                    }
                }
            }
            recv(normal_rx) -> cmd => {
                if let Ok(cmd) = cmd {
                    pending_cmd = Some(cmd);
                }
            }
            recv(open_rx) -> result => pending_open = result.ok(),
            default(Duration::from_millis(wait)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn ten_second_crossfade_keeps_partial_frames_between_updates() {
        for (rate, channels) in [(44_100, 2), (48_000, 6)] {
            let mut incoming = FadeRamp::new(Duration::from_secs(10), rate, channels, 0, true);
            let mut outgoing = FadeRamp::new(Duration::from_secs(10), rate, channels, 0, false);
            let samples = rate as u64 * channels as u64 * 10;
            for count in (0..samples).step_by(257).chain([samples]) {
                incoming.advance_from_samples(count, false);
                outgoing.advance_from_samples(count, false);
                assert_eq!(incoming.elapsed_frames, count / channels as u64);
                assert!((incoming.gain() + outgoing.gain() - 1.0).abs() < 1e-6);
            }
            assert!(incoming.is_complete() && outgoing.is_complete());
            assert_eq!(outgoing.gain(), 0.0);
        }
    }

    #[test]
    fn fade_ramp_respects_pause_and_mute() {
        let mut ramp_out = FadeRamp::new(Duration::from_secs(2), 48_000, 2, 0, false);
        assert_eq!(ramp_out.gain(), 1.0);
        assert_eq!(effective_volume(0.8, true, ramp_out.gain()), 0.0);

        // Advance 1 second (48,000 stereo frames = 96,000 samples)
        ramp_out.advance_from_samples(96_000, false);
        assert!((ramp_out.progress() - 0.5).abs() < 1e-4);
        assert!((ramp_out.gain() - 0.5).abs() < 1e-4);
        assert_eq!(effective_volume(0.8, true, ramp_out.gain()), 0.0);
        assert!((effective_volume(0.8, false, ramp_out.gain()) - 0.4).abs() < 1e-4);

        // While paused, elapsed frames must stay frozen even if sample counter changes
        ramp_out.advance_from_samples(192_000, true);
        assert!((ramp_out.progress() - 0.5).abs() < 1e-4);

        // Resume and complete remaining 1 second
        ramp_out.advance_from_samples(288_000, false);
        assert!(ramp_out.is_complete());
        assert_eq!(ramp_out.gain(), 0.0);
    }

    #[test]
    fn latest_slot_worker_cancels_stale_and_bounds_concurrency() {
        let completed = Arc::new(AtomicUsize::new(0));
        let last_id = Arc::new(AtomicUsize::new(0));
        let completed_w = completed.clone();
        let last_id_w = last_id.clone();

        let worker = LatestSlotWorker::spawn(
            "test-latest-slot",
            move |(id, cancel): (usize, Arc<AtomicBool>)| {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                completed_w.fetch_add(1, Ordering::Relaxed);
                last_id_w.store(id, Ordering::Release);
            },
        )
        .unwrap();

        let mut prev_cancel: Option<Arc<AtomicBool>> = None;
        let mut tokens = Vec::with_capacity(200);
        for i in 1..=200 {
            if let Some(tok) = prev_cancel.take() {
                tok.store(true, Ordering::Release);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            prev_cancel = Some(cancel.clone());
            tokens.push(cancel.clone());
            worker.submit((i, cancel));
        }

        // Wait briefly for the final job (200) to finish
        let start = Instant::now();
        while last_id.load(Ordering::Acquire) != 200 && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }

        assert_eq!(last_id.load(Ordering::Acquire), 200);
        assert!(tokens[..199].iter().all(|t| t.load(Ordering::Acquire)));
        assert!(!tokens[199].load(Ordering::Acquire));

        let shutdown_start = Instant::now();
        worker.shutdown();
        assert!(shutdown_start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn supervisor_backoff_recovers_across_50_disconnect_cycles() {
        let mut recovery = RecoveryBackoff::new_ready();
        assert_eq!(recovery.state, AudioDeviceState::Ready);

        let base = Instant::now();
        for cycle in 0..50 {
            let t0 = base + Duration::from_secs(cycle * 20);
            recovery.mark_unavailable(t0);
            assert_eq!(recovery.state, AudioDeviceState::Unavailable);
            assert!(!recovery.should_retry(t0 + Duration::from_millis(100)));
            assert!(recovery.should_retry(t0 + Duration::from_millis(500)));

            recovery.begin_recover();
            assert_eq!(recovery.state, AudioDeviceState::Recovering);

            // Simulate one failed retry (1000 ms backoff) before succeeding
            recovery.mark_failed(t0 + Duration::from_millis(500));
            assert_eq!(recovery.state, AudioDeviceState::Unavailable);
            assert!(!recovery.should_retry(t0 + Duration::from_millis(1000)));
            assert!(recovery.should_retry(t0 + Duration::from_millis(1500)));

            recovery.begin_recover();
            recovery.mark_ready();
            assert_eq!(recovery.state, AudioDeviceState::Ready);
            assert!(!recovery.should_retry(t0 + Duration::from_secs(10)));
        }
    }

    fn test_decode_control(cancel: Arc<AtomicBool>) -> Arc<DecodeControl> {
        Arc::new(DecodeControl {
            cancel,
            seek: Default::default(),
            seek_base_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            played_samples: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            underrun_samples: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            sample_rate: 48_000,
            channels: 2,
            active: Arc::new(AtomicBool::new(true)),
            eof_reached: Arc::new(AtomicBool::new(false)),
            decode_error: Arc::new(Mutex::new(None)),
        })
    }

    #[test]
    fn session_lifecycle_crossfade_a_to_b_preserves_outgoing_decoder_until_fade_complete() {
        let mut sessions = SessionCoordinator::new();

        let (gen_a, cancel_a) = sessions.begin_open();
        let ctrl_a = test_decode_control(cancel_a.clone());
        let sess_a = sessions
            .accept_ready(gen_a, ctrl_a)
            .expect("track A should be accepted");
        sessions.active = Some(sess_a);
        assert!(!cancel_a.load(Ordering::Acquire));

        // Begin opening track B while track A transitions to fading out.
        let (gen_b, cancel_b) = sessions.begin_open();
        let fading_a = sessions.active.take();
        assert!(
            !cancel_a.load(Ordering::Acquire),
            "track A must NOT be cancelled when track B starts opening"
        );

        // Track B finishes opening.
        let ctrl_b = test_decode_control(cancel_b.clone());
        let sess_b = sessions
            .accept_ready(gen_b, ctrl_b)
            .expect("track B should be accepted");
        sessions.active = Some(sess_b);
        assert!(
            !cancel_a.load(Ordering::Acquire),
            "track A must NOT be cancelled when track B becomes Ready"
        );
        assert!(!cancel_b.load(Ordering::Acquire));

        // Only when crossfade completes should outgoing session A be cancelled.
        fading_a.unwrap().cancel();
        assert!(cancel_a.load(Ordering::Acquire));
        assert!(!cancel_b.load(Ordering::Acquire));
    }

    #[test]
    fn session_lifecycle_rapid_a_to_b_to_c_cancels_obsolete_open_and_stale_ready() {
        let mut sessions = SessionCoordinator::new();

        let (gen_a, cancel_a) = sessions.begin_open();
        let sess_a = sessions
            .accept_ready(gen_a, test_decode_control(cancel_a.clone()))
            .unwrap();
        sessions.active = Some(sess_a);

        let (gen_b, cancel_b) = sessions.begin_open();
        let fading_a = sessions.active.take();

        // Rapidly switch to C before B finishes opening.
        let (gen_c, cancel_c) = sessions.begin_open();
        assert!(
            cancel_b.load(Ordering::Acquire),
            "obsolete opening B must be cancelled when C starts"
        );
        assert!(
            !cancel_a.load(Ordering::Acquire),
            "fading track A should remain alive until fade finishes or is replaced"
        );

        // Stale Ready from B must be cancelled without disturbing C.
        assert!(sessions
            .accept_ready(gen_b, test_decode_control(cancel_b.clone()))
            .is_none());
        assert!(!cancel_c.load(Ordering::Acquire));

        // Ready from C succeeds.
        let sess_c = sessions
            .accept_ready(gen_c, test_decode_control(cancel_c.clone()))
            .unwrap();
        sessions.active = Some(sess_c);
        assert!(!cancel_c.load(Ordering::Acquire));
        drop(fading_a);
    }

    #[test]
    fn session_lifecycle_stop_and_shutdown_cancel_all_states() {
        let mut sessions = SessionCoordinator::new();

        let (gen_a, cancel_a) = sessions.begin_open();
        let sess_a = sessions
            .accept_ready(gen_a, test_decode_control(cancel_a.clone()))
            .unwrap();
        sessions.active = Some(sess_a);

        let (_gen_b, cancel_b) = sessions.begin_open();
        assert!(!cancel_a.load(Ordering::Acquire));
        assert!(!cancel_b.load(Ordering::Acquire));

        sessions.bump_generation_and_cancel_all();
        assert!(cancel_a.load(Ordering::Acquire));
        assert!(cancel_b.load(Ordering::Acquire));
        assert!(sessions.active.is_none());
        assert!(sessions.opening.is_none());
    }

    #[test]
    fn audio_engine_coalesces_1000_volume_seek_and_prioritizes_critical_commands() {
        let (critical_tx, critical_rx) =
            channel::bounded::<CriticalAudioCommand>(CRITICAL_COMMAND_CAPACITY);
        let (normal_tx, normal_rx) = channel::bounded::<AudioCommand>(COMMAND_CHANNEL_CAPACITY);
        let (wake_tx, wake_rx) = channel::bounded::<()>(1);
        let latest_controls = Arc::new(Mutex::new(LatestAudioControls::default()));
        let engine = AudioEngine {
            gapless_epoch: Default::default(),
            critical_tx,
            normal_tx,
            latest_controls: latest_controls.clone(),
            wake_tx,
            status: Default::default(),
            gapless_events: Default::default(),
            dsp: SharedDsp::new(),
        };

        // Flood 1,000 seeks and 1,000 volume changes (latest-wins).
        for i in 0..1000 {
            engine.seek(i as f64);
            engine.set_volume((i as f32) / 1000.0);
        }
        // Saturate normal queue to capacity (256).
        for i in 0..COMMAND_CHANNEL_CAPACITY {
            assert_eq!(
                engine.send_cmd(AudioCommand::SetSpeed(1.0 + (i % 5) as f32 * 0.1)),
                Ok(())
            );
        }
        assert_eq!(
            engine.send_cmd(AudioCommand::SetSpeed(1.25)),
            Err(AudioCommandError::Full)
        );

        // Critical commands must still be accepted even when normal queue is full.
        assert_eq!(engine.try_set_muted(true), Ok(()));
        assert_eq!(engine.try_pause(), Ok(()));
        assert_eq!(engine.try_stop(), Ok(()));

        // Latest-wins controls retain the exact final values and wake signal was coalesced.
        let latest = latest_controls.lock().unwrap();
        assert_eq!(latest.seek, Some(999.0));
        assert_eq!(latest.volume, Some(0.999));
        assert!(wake_rx.try_recv().is_ok());

        // Critical receiver delivers Mute, Pause, Stop immediately.
        assert!(matches!(
            critical_rx.try_recv(),
            Ok(CriticalAudioCommand::SetMuted(true))
        ));
        assert!(matches!(
            critical_rx.try_recv(),
            Ok(CriticalAudioCommand::Pause)
        ));
        assert!(matches!(
            critical_rx.try_recv(),
            Ok(CriticalAudioCommand::Stop)
        ));
        assert_eq!(normal_rx.len(), COMMAND_CHANNEL_CAPACITY);
    }

    #[test]
    fn gapless_engine_queues_and_drains_transition_events() {
        let (critical_tx, _critical_rx) =
            channel::bounded::<CriticalAudioCommand>(CRITICAL_COMMAND_CAPACITY);
        let (normal_tx, normal_rx) = channel::bounded::<AudioCommand>(COMMAND_CHANNEL_CAPACITY);
        let (wake_tx, _wake_rx) = channel::bounded::<()>(1);
        let gapless_events = Arc::new(Mutex::new(VecDeque::new()));
        let engine = AudioEngine {
            gapless_epoch: Default::default(),
            critical_tx,
            normal_tx,
            latest_controls: Default::default(),
            wake_tx,
            status: Default::default(),
            gapless_events: gapless_events.clone(),
            dsp: SharedDsp::new(),
        };

        let store = ytmd_core::PlayerStateStore::new(80, false);
        let token = || {
            let (epoch, expected) = engine.gapless_epoch();
            store.gapless_token(42, 1, store.queue_revision(), epoch, expected)
        };
        let staged = token();
        engine.stage_gapless_next(
            staged.clone(),
            "vid_next".to_string(),
            "https://example.com/audio.m4a".to_string(),
            "audio/mp4".to_string(),
            "ua".to_string(),
            Some(12345),
        );
        engine.clear_gapless_next();
        assert!(!staged.is_current());
        let seeking = token();
        engine.seek(5.0);
        assert!(!seeking.is_current());
        assert!(matches!(
            normal_rx.try_recv(),
            Ok(AudioCommand::StageGaplessNext { .. })
        ));
        assert!(matches!(
            normal_rx.try_recv(),
            Ok(AudioCommand::ClearGaplessNext)
        ));

        gapless_events
            .lock()
            .unwrap()
            .push_back(GaplessTransitionEvent {
                token: staged,
                generation: 42,
                video_id: "vid_next".to_string(),
            });
        let event = engine.take_gapless_transition().unwrap();
        assert_eq!(event.generation, 42);
        assert_eq!(event.video_id, "vid_next");
        assert!(!event.token.is_current());
        assert!(engine.take_gapless_transition().is_none());
    }

    #[test]
    fn audio_engine_shutdown_command_cancels_and_terminates() {
        let (critical_tx, critical_rx) =
            channel::bounded::<CriticalAudioCommand>(CRITICAL_COMMAND_CAPACITY);
        let (normal_tx, _normal_rx) = channel::bounded::<AudioCommand>(COMMAND_CHANNEL_CAPACITY);
        let (wake_tx, _wake_rx) = channel::bounded::<()>(1);
        let engine = AudioEngine {
            gapless_epoch: Default::default(),
            critical_tx,
            normal_tx,
            latest_controls: Default::default(),
            wake_tx,
            status: Default::default(),
            gapless_events: Default::default(),
            dsp: SharedDsp::new(),
        };

        assert_eq!(engine.shutdown(), Ok(()));
        assert!(matches!(
            critical_rx.try_recv(),
            Ok(CriticalAudioCommand::Shutdown)
        ));
    }

    #[test]
    fn session_coordinator_1000_seeded_sequences_never_leak_or_prematurely_cancel() {
        let mut rng: u64 = 0xA110_C0DE_9876_5432;
        let mut next_u64 = || -> u64 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        for _seq in 0..1000 {
            let mut sessions = SessionCoordinator::new();
            let mut opening_tokens: Vec<(u64, Arc<AtomicBool>)> = Vec::new();
            let mut all_tokens: Vec<Arc<AtomicBool>> = Vec::new();
            let mut fading_tokens: Vec<Arc<AtomicBool>> = Vec::new();

            for _step in 0..20 {
                match next_u64() % 6 {
                    0 => {
                        let (gen, cancel) = sessions.begin_open();
                        // All unpromoted opening tokens must now be cancelled.
                        for (old_gen, old_tok) in opening_tokens.drain(..) {
                            if old_gen < gen {
                                assert!(old_tok.load(Ordering::Acquire));
                            }
                        }
                        opening_tokens.push((gen, cancel.clone()));
                        all_tokens.push(cancel);
                    }
                    1 => {
                        if let Some((gen, tok)) = opening_tokens.pop() {
                            if let Some(sess) =
                                sessions.accept_ready(gen, test_decode_control(tok.clone()))
                            {
                                // Moving previous active to fading must not cancel it.
                                if let Some(prev) = sessions.active.take() {
                                    assert!(!prev.control.cancel.load(Ordering::Acquire));
                                    fading_tokens.push(prev.control.cancel.clone());
                                }
                                sessions.active = Some(sess);
                                assert!(!tok.load(Ordering::Acquire));
                            }
                        }
                    }
                    2 => {
                        // Stale Ready from an old generation must be cancelled immediately.
                        if sessions.generation > 1 {
                            let stale_tok = Arc::new(AtomicBool::new(false));
                            assert!(sessions
                                .accept_ready(
                                    sessions.generation - 1,
                                    test_decode_control(stale_tok.clone()),
                                )
                                .is_none());
                            assert!(stale_tok.load(Ordering::Acquire));
                        }
                    }
                    3 => {
                        if let Some((gen, _)) = opening_tokens.pop() {
                            let _ = sessions.mark_open_failed(gen);
                        }
                    }
                    4 => {
                        if let Some(tok) = fading_tokens.pop() {
                            tok.store(true, Ordering::Release);
                        }
                    }
                    _ => {
                        sessions.bump_generation_and_cancel_all();
                        for tok in fading_tokens.drain(..) {
                            tok.store(true, Ordering::Release);
                        }
                    }
                }
            }

            sessions.bump_generation_and_cancel_all();
            for tok in fading_tokens {
                tok.store(true, Ordering::Release);
            }
            for (_, tok) in opening_tokens {
                assert!(tok.load(Ordering::Acquire));
            }
            assert!(sessions.opening.is_none());
            assert!(sessions.active.is_none());
            let _ = all_tokens;
        }
    }

    #[test]
    fn chaos_100_cycles_rapid_open_seek_crossfade_gapless_and_shutdown() {
        let mut sessions = SessionCoordinator::new();
        let slot = GaplessSlot::new();
        let mut recovery = RecoveryBackoff::new_ready();
        let t0 = Instant::now();

        for cycle in 0..100u64 {
            let (gen, cancel) = sessions.begin_open();
            let ctrl = test_decode_control(cancel.clone());
            let sess = sessions.accept_ready(gen, ctrl.clone()).unwrap();
            let prev = sessions.active.replace(sess);

            // Simulate crossfade on outgoing branch + rapid seek + gapless clear.
            let mut ramp = FadeRamp::new(Duration::from_secs(2), 48_000, 2, 0, false);
            ramp.advance_from_samples(96_000, false);
            assert!(ramp.gain() < 1.0);
            ctrl.request_seek((cycle % 180) as f64);
            slot.clear();

            if let Some(old) = prev {
                old.cancel();
                assert!(old.control.cancel.load(Ordering::Acquire));
            }

            if cycle % 10 == 0 {
                let now = t0 + Duration::from_secs(cycle);
                recovery.mark_unavailable(now);
                recovery.begin_recover();
                recovery.mark_ready();
                assert_eq!(recovery.state, AudioDeviceState::Ready);
            }
        }

        sessions.bump_generation_and_cancel_all();
        slot.clear();
        assert!(sessions.opening.is_none());
        assert!(sessions.active.is_none());
        assert!(!slot.has_staged());
    }
}
