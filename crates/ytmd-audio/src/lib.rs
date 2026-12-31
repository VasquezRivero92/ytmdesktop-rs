pub mod decoder;
pub mod dsp;
pub mod stream_source;

use anyhow::Result;
use crossbeam_channel::{self as channel, Receiver, Sender};
use decoder::{open_decode_file, open_decode_prefetched, open_decode_session, DecodeControl};
use dsp::{DspSource, SharedDsp, VISUALIZER_BANDS};
use rodio::cpal::traits::{DeviceTrait, HostTrait};
use rodio::{OutputStream, OutputStreamHandle, Sink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stream_source::BufferedHttpStream;
use tracing::{error, info, warn};

pub fn list_output_devices() -> Vec<String> {
    let host = rodio::cpal::default_host();
    match host.output_devices() {
        Ok(devs) => devs.filter_map(|d| d.name().ok()).collect(),
        Err(_) => Vec::new(),
    }
}

fn open_output_stream(device_name: Option<&str>) -> Result<(OutputStream, OutputStreamHandle)> {
    if let Some(target) = device_name.filter(|s| !s.trim().is_empty()) {
        let host = rodio::cpal::default_host();
        if let Ok(devs) = host.output_devices() {
            for dev in devs {
                if dev.name().ok().as_deref() == Some(target) {
                    if let Ok(pair) = OutputStream::try_from_device(&dev) {
                        info!("Opened audio output device: {target}");
                        return Ok(pair);
                    }
                }
            }
        }
        warn!("Requested audio device '{target}' not found, falling back to default");
    }
    Ok(OutputStream::try_default()?)
}

#[derive(Debug, Clone, Default)]
pub struct AudioStatus {
    pub position_secs: f64,
    pub is_playing: bool,
    pub is_finished: bool,
    pub has_track: bool,
    pub last_error: Option<String>,
}

struct PrefetchedTrack {
    video_id: String,
    mime_type: String,
    stream: BufferedHttpStream,
    cancel: Arc<AtomicBool>,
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
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetVolume(f32),
    SetMuted(bool),
    SetSpeed(f32),
    SetCrossfadeSecs(f32),
    SetOutputDevice(Option<String>),
}

#[derive(Clone)]
pub struct AudioEngine {
    tx: Sender<AudioCommand>,
    status: Arc<Mutex<AudioStatus>>,
    dsp: SharedDsp,
}

impl AudioEngine {
    #[cfg(feature = "ui-tests")]
    pub fn silent_for_ui_tests() -> Self {
        Self {
            tx: channel::unbounded().0,
            status: Default::default(),
            dsp: SharedDsp::new(),
        }
    }
    pub fn new() -> Result<Self> {
        let (tx, rx) = channel::unbounded::<AudioCommand>();
        let status = Arc::new(Mutex::new(AudioStatus::default()));
        let dsp = SharedDsp::new();
        let status_clone = status.clone();
        let dsp_clone = dsp.clone();

        std::thread::Builder::new()
            .name("ytmd-audio-thread".into())
            .spawn(move || {
                audio_thread_main(rx, status_clone, dsp_clone);
            })?;

        Ok(Self { tx, status, dsp })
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
        let _ = self.tx.send(AudioCommand::LoadAndPlay {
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
        let _ = self.tx.send(AudioCommand::LoadFileAndPlay {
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
        let _ = self.tx.send(AudioCommand::Prefetch {
            video_id,
            url,
            mime_type,
            user_agent,
            content_length,
        });
    }

    pub fn play(&self) {
        let _ = self.tx.send(AudioCommand::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(AudioCommand::Pause);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AudioCommand::Stop);
    }

    pub fn seek(&self, seconds: f64) {
        let _ = self.tx.send(AudioCommand::Seek(seconds.max(0.0)));
    }

    pub fn set_volume(&self, amplitude: f32) {
        let _ = self
            .tx
            .send(AudioCommand::SetVolume(amplitude.clamp(0.0, 1.5)));
    }

    pub fn set_muted(&self, muted: bool) {
        let _ = self.tx.send(AudioCommand::SetMuted(muted));
    }

    pub fn set_speed(&self, speed: f32) {
        let _ = self.tx.send(AudioCommand::SetSpeed(speed.clamp(0.5, 2.0)));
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
        let _ = self
            .tx
            .send(AudioCommand::SetCrossfadeSecs(secs.clamp(0.0, 12.0)));
    }

    pub fn set_output_device(&self, device_name: Option<String>) {
        let _ = self.tx.send(AudioCommand::SetOutputDevice(device_name));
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
        opened: decoder::OpenedStream,
    },
    Failed {
        generation: u64,
        error: String,
    },
}

fn audio_thread_main(rx: Receiver<AudioCommand>, status: Arc<Mutex<AudioStatus>>, dsp: SharedDsp) {
    let (mut _stream, mut stream_handle) = match open_output_stream(None) {
        Ok(pair) => pair,
        Err(e) => {
            error!("Failed to initialize audio output device: {e}");
            if let Ok(mut s) = status.lock() {
                s.last_error = Some(format!("Audio device error: {e}"));
            }
            return;
        }
    };

    let (open_tx, open_rx) = channel::unbounded::<OpenResult>();
    let mut sink: Option<Sink> = None;
    let mut decode_ctrl: Option<Arc<DecodeControl>> = None;
    let mut fading_out: Option<(Sink, Option<Arc<DecodeControl>>, Instant, Duration, f32)> = None;
    let mut fade_in: Option<(Instant, Duration)> = None;
    let mut prefetched: Option<PrefetchedTrack> = None;
    let mut current_amplitude: f32 = 0.8;
    let mut current_muted: bool = false;
    let mut current_speed: f32 = 1.0;
    let mut crossfade_secs: f32 = 0.0;
    let mut track_loaded = false;
    let mut pending_pause = false;
    let mut pending_seek = None;
    let mut finished_emitted = false;
    let mut generation: u64 = 0;

    let mut pending_cmd: Option<AudioCommand> = None;
    let mut pending_open = None;
    let mut fetching: Option<Arc<AtomicBool>> = None;

    loop {
        while let Some(cmd) = pending_cmd.take().or_else(|| rx.try_recv().ok()) {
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
                    if let Some(stop) = fetching.take() {
                        stop.store(true, Ordering::Release);
                    }
                    generation += 1;
                    let this_gen = generation;
                    pending_pause = false;
                    pending_seek = None;
                    current_amplitude = amplitude;
                    current_muted = muted;

                    if let Some((old_fade_sink, old_fade_ctrl, _, _, _)) = fading_out.take() {
                        if let Some(c) = old_fade_ctrl {
                            c.cancel();
                        }
                        old_fade_sink.stop();
                    }
                    fade_in = None;

                    if crossfade_secs > 0.05 && track_loaded {
                        if let Some(old_sink) = sink.take() {
                            let old_ctrl = decode_ctrl.take();
                            let start_vol = if current_muted {
                                0.0
                            } else {
                                current_amplitude
                            };
                            fading_out = Some((
                                old_sink,
                                old_ctrl,
                                Instant::now(),
                                Duration::from_secs_f32(crossfade_secs),
                                start_vol,
                            ));
                        }
                    } else {
                        if let Some(old_ctrl) = decode_ctrl.take() {
                            old_ctrl.cancel();
                        }
                        if let Some(old_sink) = sink.take() {
                            old_sink.stop();
                        }
                    }
                    dsp.clear_spectrum();
                    track_loaded = false;
                    finished_emitted = false;

                    if let Ok(mut s) = status.lock() {
                        s.last_error = None;
                        s.has_track = false;
                        s.is_playing = false;
                        s.is_finished = false;
                        s.position_secs = 0.0;
                    }

                    // Check if we already prefetched this exact video_id (and it hasn't errored)
                    let matched_prefetch = match (&video_id, &prefetched) {
                        (Some(vid), Some(pf)) if &pf.video_id == vid => {
                            let pf = prefetched.take().unwrap();
                            if pf.stream.has_error() {
                                warn!(video_id = %vid, "Discarding prefetched stream that encountered an error");
                                pf.cancel.store(true, Ordering::SeqCst);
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
                    let tx_clone = open_tx.clone();
                    std::thread::Builder::new()
                        .name("ytmd-stream-open".into())
                        .spawn(move || {
                            let res = if let Some(pf) = matched_prefetch {
                                info!("Using prefetched audio stream for instant start");
                                let pf_cancel = pf.cancel.clone();
                                match open_decode_prefetched(pf.stream, pf.mime_type, pf.cancel) {
                                    Ok(opened) => Ok(opened),
                                    Err(pf_err) => {
                                        warn!("Prefetched stream failed to probe ({pf_err:#}); falling back to fresh URL");
                                        pf_cancel.store(true, Ordering::SeqCst);
                                        open_decode_session(url, mime_type, user_agent, content_length)
                                    }
                                }
                            } else {
                                open_decode_session(url, mime_type, user_agent, content_length)
                            };
                            match res {
                                Ok(opened) => {
                                    let _ = tx_clone.send(OpenResult::Ready {
                                        generation: this_gen,
                                        opened,
                                    });
                                }
                                Err(e) => {
                                    let _ = tx_clone.send(OpenResult::Failed {
                                        generation: this_gen,
                                        error: format!("{e:#}"),
                                    });
                                }
                            }
                        })
                        .ok();
                }
                AudioCommand::LoadFileAndPlay {
                    path,
                    amplitude,
                    muted,
                } => {
                    if let Some(stop) = fetching.take() {
                        stop.store(true, Ordering::Release);
                    }
                    generation += 1;
                    let this_gen = generation;
                    pending_pause = false;
                    pending_seek = None;
                    current_amplitude = amplitude;
                    current_muted = muted;

                    if let Some((old_fade_sink, old_fade_ctrl, _, _, _)) = fading_out.take() {
                        if let Some(c) = old_fade_ctrl {
                            c.cancel();
                        }
                        old_fade_sink.stop();
                    }
                    fade_in = None;

                    if crossfade_secs > 0.05 && track_loaded {
                        if let Some(old_sink) = sink.take() {
                            let old_ctrl = decode_ctrl.take();
                            let start_vol = if current_muted {
                                0.0
                            } else {
                                current_amplitude
                            };
                            fading_out = Some((
                                old_sink,
                                old_ctrl,
                                Instant::now(),
                                Duration::from_secs_f32(crossfade_secs),
                                start_vol,
                            ));
                        }
                    } else {
                        if let Some(old_ctrl) = decode_ctrl.take() {
                            old_ctrl.cancel();
                        }
                        if let Some(old_sink) = sink.take() {
                            old_sink.stop();
                        }
                    }
                    dsp.clear_spectrum();
                    track_loaded = false;
                    finished_emitted = false;

                    if let Ok(mut s) = status.lock() {
                        s.last_error = None;
                        s.has_track = false;
                        s.is_playing = false;
                        s.is_finished = false;
                        s.position_secs = 0.0;
                    }

                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }
                    let tx_clone = open_tx.clone();
                    std::thread::Builder::new()
                        .name("ytmd-file-open".into())
                        .spawn(move || match open_decode_file(path) {
                            Ok(opened) => {
                                let _ = tx_clone.send(OpenResult::Ready {
                                    generation: this_gen,
                                    opened,
                                });
                            }
                            Err(e) => {
                                let _ = tx_clone.send(OpenResult::Failed {
                                    generation: this_gen,
                                    error: format!("{e:#}"),
                                });
                            }
                        })
                        .ok();
                }
                AudioCommand::Prefetch {
                    video_id,
                    url,
                    mime_type,
                    user_agent,
                    content_length,
                } => {
                    // Long tracks (>6 MB) use PagedStreamReader; skip RAM prefetching them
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
                        old.cancel.store(true, Ordering::SeqCst);
                    }
                    let cancel = Arc::new(AtomicBool::new(false));
                    if let Some(old) = fetching.replace(cancel.clone()) {
                        old.store(true, Ordering::Release);
                    }
                    let tx = open_tx.clone();
                    if let Err(err) = std::thread::Builder::new()
                        .name("ytmd-prefetch-open".into())
                        .spawn(move || {
                            match BufferedHttpStream::open_url(
                                url,
                                user_agent,
                                content_length,
                                cancel.clone(),
                            ) {
                                Ok(stream) => {
                                    if cancel.load(Ordering::Acquire) {
                                        return;
                                    }
                                    let result = OpenResult::Prefetch(PrefetchedTrack {
                                        video_id,
                                        mime_type,
                                        stream,
                                        cancel: cancel.clone(),
                                    });
                                    if tx.send(result).is_err() {
                                        cancel.store(true, Ordering::Release);
                                    }
                                }
                                Err(err) => warn!(%err,"Prefetch failed"),
                            }
                        })
                    {
                        warn!(%err,"Cannot schedule prefetch");
                    }
                }
                AudioCommand::Play => {
                    pending_pause = false;
                    if let Some((s, ..)) = &fading_out {
                        s.play();
                    }
                    if let Some(ref s) = sink {
                        s.play();
                    }
                }
                AudioCommand::Pause => {
                    pending_pause = true;
                    if let Some((s, ..)) = &fading_out {
                        s.pause();
                    }
                    if let Some(ref s) = sink {
                        s.pause();
                    }
                    dsp.clear_spectrum();
                }
                AudioCommand::Stop => {
                    if let Some(old) = prefetched.take() {
                        old.cancel.store(true, Ordering::Release);
                    }
                    if let Some(stop) = fetching.take() {
                        stop.store(true, Ordering::Release);
                    }
                    generation += 1;
                    if let Some((old_fade_sink, old_fade_ctrl, _, _, _)) = fading_out.take() {
                        if let Some(c) = old_fade_ctrl {
                            c.cancel();
                        }
                        old_fade_sink.stop();
                    }
                    fade_in = None;
                    if let Some(old_ctrl) = decode_ctrl.take() {
                        old_ctrl.cancel();
                    }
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
                AudioCommand::Seek(secs) => {
                    if let Some(ref ctrl) = decode_ctrl {
                        ctrl.request_seek(secs);
                    } else {
                        pending_seek = Some(secs);
                    }
                }
                AudioCommand::SetVolume(amp) => {
                    current_amplitude = amp;
                    if let Some(ref s) = sink {
                        s.set_volume(if current_muted {
                            0.0
                        } else {
                            current_amplitude
                        });
                    }
                }
                AudioCommand::SetMuted(muted) => {
                    current_muted = muted;
                    if let Some(ref s) = sink {
                        s.set_volume(if current_muted {
                            0.0
                        } else {
                            current_amplitude
                        });
                    }
                }
                AudioCommand::SetSpeed(speed) => {
                    current_speed = speed.clamp(0.5, 2.0);
                    if let Some(ref s) = sink {
                        s.set_speed(current_speed);
                    }
                }
                AudioCommand::SetCrossfadeSecs(secs) => {
                    crossfade_secs = secs.clamp(0.0, 12.0);
                }
                AudioCommand::SetOutputDevice(dev_name) => {
                    match open_output_stream(dev_name.as_deref()) {
                        Ok((new_stream, new_handle)) => {
                            _stream = new_stream;
                            stream_handle = new_handle;
                        }
                        Err(e) => {
                            error!("Failed to switch audio output device: {e}");
                        }
                    }
                }
            }
        }

        while let Some(res) = pending_open.take().or_else(|| open_rx.try_recv().ok()) {
            match res {
                OpenResult::Prefetch(track) => {
                    if fetching
                        .as_ref()
                        .is_some_and(|token| Arc::ptr_eq(token, &track.cancel))
                    {
                        fetching = None;
                        prefetched = Some(track);
                    } else {
                        track.cancel.store(true, Ordering::Release);
                    }
                }
                OpenResult::Ready {
                    generation: res_gen,
                    opened,
                } => {
                    if res_gen != generation {
                        opened.control.cancel();
                        continue;
                    }
                    match Sink::try_new(&stream_handle) {
                        Ok(new_sink) => {
                            let target_vol = if current_muted {
                                0.0
                            } else {
                                current_amplitude
                            };
                            if crossfade_secs > 0.05 && fading_out.is_some() {
                                new_sink.set_volume(0.0);
                                fade_in =
                                    Some((Instant::now(), Duration::from_secs_f32(crossfade_secs)));
                            } else {
                                new_sink.set_volume(target_vol);
                                fade_in = None;
                            }
                            new_sink.set_speed(current_speed);
                            let dsp_source = DspSource::new(opened.source, dsp.clone());
                            if let Some(pos) = pending_seek.take() {
                                opened.control.request_seek(pos);
                            }
                            if pending_pause {
                                new_sink.pause();
                            }
                            new_sink.append(dsp_source);
                            if !pending_pause {
                                new_sink.play();
                            }
                            sink = Some(new_sink);
                            decode_ctrl = Some(opened.control);
                            track_loaded = true;
                            finished_emitted = false;
                            if let Ok(mut s) = status.lock() {
                                s.last_error = None;
                                s.has_track = true;
                                s.is_playing = !pending_pause;
                                s.is_finished = false;
                                s.position_secs = 0.0;
                            }
                            info!("Started native symphonia+rodio+DSP audio playback");
                        }
                        Err(e) => {
                            opened.control.cancel();
                            error!("Failed to create audio Sink: {e}");
                            if let Ok(mut s) = status.lock() {
                                s.last_error = Some(e.to_string());
                            }
                        }
                    }
                }
                OpenResult::Failed {
                    generation: res_gen,
                    error: err_msg,
                } => {
                    if res_gen != generation {
                        continue;
                    }
                    error!("Failed to open audio decode session: {err_msg}");
                    if let Ok(mut s) = status.lock() {
                        s.last_error = Some(err_msg);
                    }
                }
            }
        }

        if let Some((ref old_sink, _, started, dur, start_vol)) = fading_out {
            let t = (started.elapsed().as_secs_f32() / dur.as_secs_f32().max(0.05)).clamp(0.0, 1.0);
            if t >= 1.0 || old_sink.empty() {
                if let Some((s, ctrl, _, _, _)) = fading_out.take() {
                    if let Some(c) = ctrl {
                        c.cancel();
                    }
                    s.stop();
                }
            } else {
                old_sink.set_volume(start_vol * (1.0 - t));
            }
        }

        if let Some((started, dur)) = fade_in {
            let t = (started.elapsed().as_secs_f32() / dur.as_secs_f32().max(0.05)).clamp(0.0, 1.0);
            let target_vol = if current_muted {
                0.0
            } else {
                current_amplitude
            };
            if let Some(ref active_sink) = sink {
                active_sink.set_volume(target_vol * t);
            }
            if t >= 1.0 {
                fade_in = None;
            }
        }

        if let Some(ref active_sink) = sink {
            let is_empty = active_sink.empty();
            let is_paused = active_sink.is_paused();
            let pos = decode_ctrl
                .as_ref()
                .map(|c| c.position_secs())
                .unwrap_or_else(|| active_sink.get_pos().as_secs_f64());
            let reached_eof = decode_ctrl.as_ref().map(|c| c.is_eof()).unwrap_or(false);
            let err = decode_ctrl.as_ref().and_then(|c| c.last_error());

            if let Ok(mut s) = status.lock() {
                s.position_secs = pos;
                s.has_track = track_loaded;
                s.is_playing = track_loaded && !is_empty && !is_paused;
                if track_loaded && is_empty && !finished_emitted {
                    if reached_eof {
                        s.is_finished = true;
                        finished_emitted = true;
                    } else if let Some(err_msg) = err {
                        s.last_error = Some(err_msg);
                        finished_emitted = true;
                    }
                }
            }
        }

        let wait = if fading_out.is_some() || fade_in.is_some() {
            16
        } else if sink.is_some() && !pending_pause {
            50
        } else {
            500
        };
        channel::select! {
            recv(rx)->cmd=>match cmd{
                Ok(cmd)=>pending_cmd=Some(cmd),
                Err(_)=>{
                    if let Some(token)=fetching.take(){token.store(true,Ordering::Release);}
                    if let Some(old)=prefetched.take(){old.cancel.store(true,Ordering::Release);}
                    if let Some(ctrl)=decode_ctrl.take(){ctrl.cancel();}
                    break;
                }
            },
            recv(open_rx)->result=>pending_open=result.ok(),
            default(Duration::from_millis(wait))=>{}
        }
    }
}
