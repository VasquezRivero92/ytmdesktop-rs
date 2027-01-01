use rodio::Source;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ytmd_core::EQ_BAND_FREQS;

pub const VISUALIZER_BANDS: usize = 24;

#[derive(Debug, Clone)]
pub struct DspSettings {
    pub eq_enabled: bool,
    pub eq_bands_db: [f32; 10],
    pub normalize_volume: bool,
    pub skip_silence: bool,
    pub generation: u64,
}

impl Default for DspSettings {
    fn default() -> Self {
        Self {
            eq_enabled: false,
            eq_bands_db: [0.0; 10],
            normalize_volume: false,
            skip_silence: false,
            generation: 0,
        }
    }
}

#[derive(Clone)]
pub struct SharedDsp {
    spectrum_requested: Arc<AtomicBool>,
    settings_gen: Arc<AtomicU64>,
    analysis: Arc<Mutex<(std::collections::VecDeque<f32>, f32)>>,
    pub settings: Arc<Mutex<DspSettings>>,
    pub spectrum: Arc<Mutex<[f32; VISUALIZER_BANDS]>>,
}

const ANALYSIS_HISTORY: usize = 1600;
static HANN: std::sync::LazyLock<[f32; 512]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| 0.5 * (1. - (2. * PI * i as f32 / 511.).cos()))
});

impl Default for SharedDsp {
    fn default() -> Self {
        // Prepare the visualizer outside the audio callback.
        std::sync::LazyLock::force(&HANN);
        Self {
            spectrum_requested: Default::default(),
            settings_gen: Default::default(),
            analysis: Arc::new(Mutex::new((
                std::collections::VecDeque::with_capacity(ANALYSIS_HISTORY),
                0.0,
            ))),
            settings: Default::default(),
            spectrum: Default::default(),
        }
    }
}

impl SharedDsp {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_equalizer(&self, enabled: bool, bands_db: [f32; 10]) {
        if let Ok(mut s) = self.settings.lock() {
            s.eq_enabled = enabled;
            for (dst, src) in s.eq_bands_db.iter_mut().zip(bands_db.iter()) {
                *dst = src.clamp(-12.0, 12.0);
            }
            s.generation = s.generation.wrapping_add(1);
            self.settings_gen.store(s.generation, Ordering::Release);
        }
    }

    pub fn set_normalize(&self, enabled: bool) {
        if let Ok(mut s) = self.settings.lock() {
            s.normalize_volume = enabled;
            s.generation = s.generation.wrapping_add(1);
            self.settings_gen.store(s.generation, Ordering::Release);
        }
    }

    pub fn set_skip_silence(&self, enabled: bool) {
        if let Ok(mut s) = self.settings.lock() {
            s.skip_silence = enabled;
            s.generation = s.generation.wrapping_add(1);
            self.settings_gen.store(s.generation, Ordering::Release);
        }
    }

    pub fn spectrum_snapshot(&self) -> [f32; VISUALIZER_BANDS] {
        self.spectrum_requested
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.spectrum
            .lock()
            .map(|g| *g)
            .unwrap_or([0.0; VISUALIZER_BANDS])
    }

    pub fn peak(&self) -> f32 {
        self.analysis
            .lock()
            .ok()
            .and_then(|a| a.0.back().copied())
            .unwrap_or_default()
    }
    pub fn tempo(&self) -> Option<f32> {
        let (env, hz) = self.analysis.lock().ok()?.clone();
        if hz < 1. || env.len() < (hz * 6.) as usize {
            return None;
        }
        let onset: Vec<_> = env
            .iter()
            .skip(1)
            .zip(env.iter())
            .map(|(a, b)| (a - b).max(0.))
            .collect();
        let power = onset.iter().map(|v| v * v).sum::<f32>();
        if power < 0.01 {
            return None;
        }
        let mut best = (0.18, None);
        for lag in (hz * 60. / 180.).ceil() as usize..=(hz * 60. / 70.) as usize {
            let score = onset
                .iter()
                .zip(onset.iter().skip(lag))
                .map(|(a, b)| a * b)
                .sum::<f32>()
                / power;
            if score > best.0 {
                best = (score, Some(60. * hz / lag as f32));
            }
        }
        best.1
    }
    pub fn clear_spectrum(&self) {
        if let Ok(mut a) = self.analysis.lock() {
            a.0.clear();
        }
        if let Ok(mut sp) = self.spectrum.lock() {
            *sp = [0.0; VISUALIZER_BANDS];
        }
    }
}

#[derive(Clone, Copy)]
struct BiquadCoeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Default for BiquadCoeffs {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

impl BiquadCoeffs {
    /// RBJ peaking EQ filter.
    fn peaking(freq_hz: f32, sample_rate: f32, gain_db: f32, q: f32) -> Self {
        if gain_db.abs() < 0.05 || freq_hz >= sample_rate * 0.48 {
            return Self::default();
        }
        let a = 10.0_f32.powf(gain_db / 40.0);
        let w0 = 2.0 * PI * freq_hz / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BiquadState {
    z1: f32,
    z2: f32,
}

impl BiquadState {
    #[inline]
    fn process(&mut self, x: f32, c: &BiquadCoeffs) -> f32 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        y
    }
}

/// Real-time 10-band EQ + RMS loudness normalizer + 24-band spectrum analyzer.
pub struct DspSource<S> {
    inner: S,
    shared: SharedDsp,
    channels: usize,
    sample_rate: f32,
    cur_channel: usize,
    last_gen: u64,
    eq_enabled: bool,
    normalize_enabled: bool,
    skip_silence: bool,
    silence_samples: usize,
    silence_threshold_samples: usize,
    wake_frame: Box<[f32]>,
    buffered_frame: bool,
    is_starved: fn(&S) -> bool,
    coeffs: [BiquadCoeffs; 10],
    states: Vec<[BiquadState; 10]>,
    // Loudness normalizer state
    rms_env: f32,
    gain_smooth: f32,
    // Visualizer mono ring buffer
    mono_acc: f32,
    vis_buf: Vec<f32>,
    vis_coeffs: [f32; VISUALIZER_BANDS],
    samples_since_sync: usize,
}

impl<S: Source<Item = f32>> DspSource<S> {
    pub fn new(inner: S, shared: SharedDsp) -> Self {
        let channels = inner.channels().max(1) as usize;
        let sample_rate = inner.sample_rate().max(8000) as f32;

        // Log-spaced center frequencies from 55 Hz to 14 kHz for 24 visualizer bars
        let mut vis_freqs = [0.0_f32; VISUALIZER_BANDS];
        let f_min = 55.0_f32;
        let f_max = (sample_rate * 0.42).min(14000.0);
        for (i, slot) in vis_freqs.iter_mut().enumerate() {
            let t = i as f32 / (VISUALIZER_BANDS - 1) as f32;
            *slot = f_min * (f_max / f_min).powf(t);
        }

        let mut this = Self {
            inner,
            shared,
            channels,
            sample_rate,
            cur_channel: 0,
            last_gen: u64::MAX,
            eq_enabled: false,
            normalize_enabled: false,
            skip_silence: false,
            silence_samples: 0,
            wake_frame: vec![0.0; channels].into_boxed_slice(),
            buffered_frame: false,
            is_starved: |_| false,
            silence_threshold_samples: (sample_rate * channels as f32 * 0.45) as usize,
            coeffs: [BiquadCoeffs::default(); 10],
            states: vec![[BiquadState::default(); 10]; channels],
            rms_env: 0.15,
            gain_smooth: 1.0,
            mono_acc: 0.0,
            vis_buf: Vec::with_capacity(512),
            vis_coeffs: vis_freqs.map(|freq| {
                let k = (0.5 + 512. * freq / sample_rate).floor();
                2. * (2. * PI * k / 512.).cos()
            }),
            samples_since_sync: 0,
        };
        this.sync_settings();
        this
    }

    pub(crate) fn with_underrun_check(mut self, check: fn(&S) -> bool) -> Self {
        self.is_starved = check;
        self
    }

    fn next_input(&mut self) -> Option<f32> {
        if self.cur_channel == 0 {
            self.buffered_frame = false;
            if self.skip_silence && self.silence_samples >= self.silence_threshold_samples {
                // Examine complete frames so a right-only onset stays on the right.
                // Synthetic silence from an empty ring must never be fast-forwarded.
                for _ in 0..1024 {
                    for sample in &mut self.wake_frame {
                        *sample = self.inner.next()?;
                    }
                    if (self.is_starved)(&self.inner)
                        || self.wake_frame.iter().any(|s| s.abs() >= 0.006)
                    {
                        self.silence_samples = 0;
                        break;
                    }
                }
                self.buffered_frame = true;
            }
        }
        let sample = if self.buffered_frame {
            self.wake_frame[self.cur_channel]
        } else {
            self.inner.next()?
        };
        if self.skip_silence {
            if sample.abs() < 0.004 && !(self.is_starved)(&self.inner) {
                self.silence_samples = self.silence_samples.saturating_add(1);
            } else {
                self.silence_samples = 0;
            }
        }
        Some(sample)
    }

    fn sync_settings(&mut self) {
        let current_gen = self.shared.settings_gen.load(Ordering::Acquire);
        if current_gen == self.last_gen {
            return;
        }
        let snap = match self.shared.settings.try_lock() {
            Ok(g) => {
                if g.generation == self.last_gen {
                    return;
                }
                g.clone()
            }
            Err(_) => return,
        };
        self.last_gen = snap.generation;
        self.eq_enabled = snap.eq_enabled;
        self.normalize_enabled = snap.normalize_volume;
        self.skip_silence = snap.skip_silence;
        if !self.skip_silence {
            self.silence_samples = 0;
        }
        for (i, &freq) in EQ_BAND_FREQS.iter().enumerate() {
            self.coeffs[i] =
                BiquadCoeffs::peaking(freq, self.sample_rate, snap.eq_bands_db[i], 1.41);
        }
    }

    fn update_visualizer(&mut self) {
        let n = self.vis_buf.len();
        if n < 256 {
            return;
        }
        if let Ok(mut a) = self.shared.analysis.try_lock() {
            a.1 = self.sample_rate / n as f32;
            if a.0.len() >= ANALYSIS_HISTORY {
                a.0.pop_front();
            }
            a.0.push_back(self.vis_buf.iter().fold(0_f32, |v, x| v.max(x.abs())));
        }
        // Energy stays available to the waveform and tempo estimator in the background.
        if !self
            .shared
            .spectrum_requested
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.vis_buf.clear();
            return;
        }
        for (x, w) in self.vis_buf.iter_mut().zip(HANN.iter()) {
            *x *= w;
        }
        let mut bands = [0.0_f32; VISUALIZER_BANDS];
        for (b_idx, &coeff) in self.vis_coeffs.iter().enumerate() {
            let mut s0;
            let mut s1 = 0.0_f32;
            let mut s2 = 0.0_f32;
            for &sample in &self.vis_buf {
                s0 = sample + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            let mag = (power.sqrt() / (n as f32 * 0.25)).clamp(0.0, 4.0);
            // Perceptual log compression
            let norm = ((1.0 + mag * 8.0).ln() / (1.0 + 8.0_f32).ln()).clamp(0.0, 1.0);
            bands[b_idx] = norm;
        }

        if let Ok(mut sp) = self.shared.spectrum.try_lock() {
            for i in 0..VISUALIZER_BANDS {
                let target = bands[i];
                if target > sp[i] {
                    sp[i] = sp[i] * 0.35 + target * 0.65;
                } else {
                    sp[i] = sp[i] * 0.78 + target * 0.22;
                }
            }
        }
        self.vis_buf.clear();
    }
}

impl<S: Source<Item = f32>> Iterator for DspSource<S> {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let mut sample = self.next_input()?;

        self.samples_since_sync += 1;
        if self.samples_since_sync >= 2048 {
            self.samples_since_sync = 0;
            self.sync_settings();
        }

        if !sample.is_finite() {
            sample = 0.0;
        }

        let ch = self.cur_channel;
        if self.eq_enabled {
            let st = &mut self.states[ch];
            for (filter, coeff) in st.iter_mut().zip(self.coeffs.iter()) {
                sample = filter.process(sample, coeff);
            }
        }

        if self.normalize_enabled {
            let sq = sample * sample;
            self.rms_env = self.rms_env * 0.9995 + sq * 0.0005;
            let rms = self.rms_env.sqrt().max(0.01);
            let target_gain = (0.18 / rms).clamp(0.45, 2.2);
            self.gain_smooth = self.gain_smooth * 0.998 + target_gain * 0.002;
            sample *= self.gain_smooth;
        }

        // Soft limiter to prevent digital clipping only when DSP processing can boost gain
        if (self.eq_enabled || self.normalize_enabled) && sample.abs() > 0.92 {
            sample = sample.tanh();
        }
        if !sample.is_finite() {
            sample = 0.0;
        }

        // Feed mono mix to visualizer
        self.mono_acc += sample;
        self.cur_channel += 1;
        if self.cur_channel >= self.channels {
            let mono = self.mono_acc / self.channels as f32;
            self.mono_acc = 0.0;
            self.cur_channel = 0;
            self.vis_buf.push(mono);
            if self.vis_buf.len() >= 512 {
                self.update_visualizer();
            }
        }

        Some(sample)
    }
}

impl<S: Source<Item = f32>> Source for DspSource<S> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SineSource {
        freq: f32,
        rate: u32,
        idx: usize,
        total: usize,
    }

    impl Iterator for SineSource {
        type Item = f32;
        fn next(&mut self) -> Option<f32> {
            if self.idx >= self.total {
                return None;
            }
            let t = self.idx as f32 / self.rate as f32;
            self.idx += 1;
            Some((2.0 * PI * self.freq * t).sin() * 0.5)
        }
    }

    impl Source for SineSource {
        fn current_frame_len(&self) -> Option<usize> {
            None
        }
        fn channels(&self) -> u16 {
            1
        }
        fn sample_rate(&self) -> u32 {
            self.rate
        }
        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    #[test]
    fn rhythmic_peaks_estimate_120_bpm() {
        let dsp = SharedDsp::new();
        *dsp.analysis.lock().unwrap() = (
            (0..1000)
                .map(|i| if i % 50 == 0 { 1. } else { 0. })
                .collect(),
            100.,
        );
        assert_eq!(dsp.tempo(), Some(120.));
        dsp.clear_spectrum();
        assert!(dsp.tempo().is_none());
    }
    #[test]
    fn hidden_visualizer_avoids_spectrum_but_tracks_peaks() {
        let shared = SharedDsp::new();
        let src = SineSource {
            freq: 440.,
            rate: 48000,
            idx: 0,
            total: 4096,
        };
        let mut dsp = DspSource::new(src, shared.clone());
        assert_eq!(dsp.by_ref().take(2048).count(), 2048);
        assert!(shared.peak() > 0.);
        assert!(shared.spectrum_snapshot().iter().all(|x| *x == 0.));
        dsp.for_each(drop);
        assert!(shared.spectrum_snapshot().iter().any(|x| *x > 0.));
    }
    #[test]
    fn dsp_eq_and_visualizer_produce_valid_output() {
        let shared = SharedDsp::new();
        shared.spectrum_snapshot();
        shared.set_equalizer(true, [6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        shared.set_normalize(true);

        let src = SineSource {
            freq: 440.0,
            rate: 48000,
            idx: 0,
            total: 4096,
        };
        let dsp = DspSource::new(src, shared.clone());
        let samples: Vec<f32> = dsp.collect();
        assert_eq!(samples.len(), 4096);
        assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 1.05));

        let spec = shared.spectrum_snapshot();
        assert!(
            spec.iter().any(|&v| v > 0.05),
            "visualizer should detect 440Hz energy"
        );
    }

    #[test]
    fn dsp_skip_silence_shortens_long_silent_runs() {
        struct SilentThenTone {
            idx: usize,
            silent_len: usize,
            tone_len: usize,
        }
        impl Iterator for SilentThenTone {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                let i = self.idx;
                self.idx += 1;
                if i < self.silent_len {
                    Some(0.0)
                } else if i < self.silent_len + self.tone_len {
                    Some(0.5)
                } else {
                    None
                }
            }
        }
        impl Source for SilentThenTone {
            fn current_frame_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> u16 {
                1
            }
            fn sample_rate(&self) -> u32 {
                8000
            }
            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let shared = SharedDsp::new();
        shared.set_skip_silence(true);
        let src = SilentThenTone {
            idx: 0,
            silent_len: 16000, // 2 seconds of silence
            tone_len: 1000,
        };
        let dsp = DspSource::new(src, shared);
        let samples: Vec<f32> = dsp.collect();
        // Should have skipped most of the 2s silence while preserving the tone
        assert!(
            samples.len() < 8000,
            "expected silence to be trimmed, got {}",
            samples.len()
        );
        assert!(samples.iter().filter(|&&s| s > 0.3).count() >= 990);
    }

    #[test]
    fn skip_silence_preserves_the_first_frame_and_channel_order() {
        for channels in [2u16, 6] {
            let mut data = vec![0.0; 8_000 * channels as usize];
            let signal: Vec<f32> = (0..channels).map(|ch| ch as f32 / 10.0).collect();
            for _ in 0..32 {
                data.extend_from_slice(&signal);
            }
            let source = rodio::buffer::SamplesBuffer::new(channels, 8_000, data);
            let shared = SharedDsp::new();
            shared.set_skip_silence(true);
            let out: Vec<_> = DspSource::new(source, shared).collect();
            assert_eq!(out.len() % channels as usize, 0);
            let frames = out.len() / channels as usize;
            assert!((3_600..4_000).contains(&frames));
            for frame in out.chunks_exact(channels as usize).rev().take(32) {
                assert_eq!(frame, signal.as_slice());
            }
        }
    }

    #[test]
    fn dsp_next_never_blocks_when_locks_are_held() {
        let shared = SharedDsp::new();
        shared.spectrum_snapshot();
        shared.set_equalizer(true, [3.0; 10]);

        let src = SineSource {
            freq: 440.0,
            rate: 48000,
            idx: 0,
            total: 4096,
        };
        let mut dsp = DspSource::new(src, shared.clone());

        // Request spectrum while unlocked, then hold both mutexes on the same thread;
        // DspSource::next must not deadlock.
        shared.spectrum_snapshot();
        let _settings_guard = shared.settings.lock().unwrap();
        let _spectrum_guard = shared.spectrum.lock().unwrap();
        shared.settings_gen.store(99, Ordering::Release);

        let count = dsp.by_ref().take(4096).count();
        assert_eq!(count, 4096);
    }

    #[test]
    fn dsp_sanitizes_nan_inf_and_recovers_filter_state() {
        struct PoisonThenSine {
            idx: usize,
        }
        impl Iterator for PoisonThenSine {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                let i = self.idx;
                self.idx += 1;
                match i {
                    0 => Some(f32::NAN),
                    1 => Some(f32::INFINITY),
                    2 => Some(f32::NEG_INFINITY),
                    3..=4099 => Some((2.0 * PI * 1000.0 * (i as f32 / 48_000.0)).sin() * 0.25),
                    _ => None,
                }
            }
        }
        impl Source for PoisonThenSine {
            fn current_frame_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> u16 {
                1
            }
            fn sample_rate(&self) -> u32 {
                48_000
            }
            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let shared = SharedDsp::new();
        shared.set_equalizer(true, [4.0; 10]);
        shared.set_normalize(true);
        let dsp = DspSource::new(PoisonThenSine { idx: 0 }, shared);
        let out: Vec<f32> = dsp.collect();
        assert_eq!(out.len(), 4100);
        assert!(out.iter().all(|s| s.is_finite()));
        assert!(out[1000..].iter().any(|&s| s.abs() > 0.05));
    }

    #[test]
    fn dsp_preserves_stereo_channel_isolation() {
        struct LeftOnlySine {
            idx: usize,
            frames: usize,
        }
        impl Iterator for LeftOnlySine {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                if self.idx >= self.frames * 2 {
                    return None;
                }
                let frame = self.idx / 2;
                let ch = self.idx % 2;
                self.idx += 1;
                if ch == 0 {
                    Some((2.0 * PI * 1000.0 * (frame as f32 / 48_000.0)).sin() * 0.4)
                } else {
                    Some(0.0)
                }
            }
        }
        impl Source for LeftOnlySine {
            fn current_frame_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> u16 {
                2
            }
            fn sample_rate(&self) -> u32 {
                48_000
            }
            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let shared = SharedDsp::new();
        shared.set_equalizer(true, [6.0; 10]);
        let dsp = DspSource::new(
            LeftOnlySine {
                idx: 0,
                frames: 4096,
            },
            shared,
        );
        let out: Vec<f32> = dsp.collect();
        for (i, &s) in out.iter().enumerate() {
            if i % 2 == 1 {
                assert!(
                    s.abs() < 1e-6,
                    "right channel leaked non-zero sample {s} at {i}"
                );
            }
        }
    }

    #[test]
    fn dsp_eq_band_gain_matches_target_within_tolerance() {
        // 1 kHz is EQ_BAND_FREQS[5]; boost it by +6 dB and verify RMS gain matches within ±1.0 dB.
        let mut bands = [0.0; 10];
        bands[5] = 6.0;

        struct ScaledSine {
            freq: f32,
            rate: u32,
            idx: usize,
            total: usize,
        }
        impl Iterator for ScaledSine {
            type Item = f32;
            fn next(&mut self) -> Option<f32> {
                if self.idx >= self.total {
                    return None;
                }
                let t = self.idx as f32 / self.rate as f32;
                self.idx += 1;
                Some((2.0 * PI * self.freq * t).sin() * 0.15)
            }
        }
        impl Source for ScaledSine {
            fn current_frame_len(&self) -> Option<usize> {
                None
            }
            fn channels(&self) -> u16 {
                1
            }
            fn sample_rate(&self) -> u32 {
                self.rate
            }
            fn total_duration(&self) -> Option<Duration> {
                None
            }
        }

        let make_sine = || ScaledSine {
            freq: EQ_BAND_FREQS[5],
            rate: 48_000,
            idx: 0,
            total: 9600,
        };

        let ref_samples: Vec<f32> = make_sine().collect();
        let shared = SharedDsp::new();
        shared.set_equalizer(true, bands);
        let eq_samples: Vec<f32> = DspSource::new(make_sine(), shared).collect();

        // Measure steady-state RMS in the second half to skip biquad transient.
        let rms = |slice: &[f32]| -> f32 {
            let sum_sq: f32 = slice.iter().map(|s| s * s).sum();
            (sum_sq / slice.len() as f32).sqrt()
        };
        let ref_rms = rms(&ref_samples[4800..]);
        let eq_rms = rms(&eq_samples[4800..]);
        let gain_db = 20.0 * (eq_rms / ref_rms).log10();
        assert!(
            (gain_db - 6.0).abs() < 1.0,
            "expected ~+6.0 dB at 1 kHz, got {gain_db:.2} dB"
        );
    }
}
