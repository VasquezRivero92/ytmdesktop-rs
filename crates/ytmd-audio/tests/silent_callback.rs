//! Offline sample processing only. No sink, microphone, or output device.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use ytmd_audio::decoder::PcmStreamSource;
use ytmd_audio::dsp::SharedDsp;
use ytmd_audio::gapless::{GaplessChainSource, GaplessSlot};
use ytmd_audio::ring_buffer::pcm_ring_buffer;

#[test]
fn pcm_and_dsp_callback_budget() {
    // 480 stereo frames at 48 kHz per block. The optimized run wraps the
    // visualizer history and exercises its full capacity more than once.
    const SAMPLES: usize = 960;
    let blocks = if cfg!(debug_assertions) { 200 } else { 4_000 };
    let (mut producer, consumer) = pcm_ring_buffer(4096);
    let active = Arc::new(AtomicBool::new(true));
    let played = Arc::new(AtomicU64::new(0));
    let underruns = Arc::new(AtomicU64::new(0));
    let pcm = PcmStreamSource::new(
        consumer,
        2,
        48_000,
        active.clone(),
        Default::default(),
        played.clone(),
        underruns.clone(),
    );
    let shared = SharedDsp::new();
    shared.set_equalizer(true, [3.0; 10]);
    shared.set_normalize(true);
    shared.set_skip_silence(true);
    let mut render =
        GaplessChainSource::new(pcm, GaplessSlot::new(), None).with_dsp(shared.clone());
    let samples: [f32; SAMPLES] = std::array::from_fn(|i| ((i % 127) as f32 - 63.0) / 256.0);
    let mut output = [0.0; SAMPLES];
    let mut durations = Vec::with_capacity(blocks);
    for block in 0..blocks {
        assert_eq!(producer.push_slice(&samples), SAMPLES);
        std::hint::black_box(shared.spectrum_snapshot());
        if block % 100 == 0 {
            shared.set_equalizer(true, [if block % 200 == 0 { 4.0 } else { -2.0 }; 10]);
        }
        let allocation = allocation_counter::measure(|| {
            let start = Instant::now();
            for value in &mut output {
                *value = render.next().unwrap();
            }
            durations.push(start.elapsed());
        });
        assert_eq!(
            allocation.count_total, 0,
            "heap allocation in block {block}"
        );
        assert_eq!(allocation.count_current, 0, "heap release in block {block}");
        assert!(output.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
    }
    active.store(false, Ordering::Release);
    assert_eq!(render.next(), None);
    assert_eq!(played.load(Ordering::Acquire), (blocks * SAMPLES) as u64);
    assert_eq!(underruns.load(Ordering::Acquire), 0);
    durations.sort_unstable();
    let late = durations
        .iter()
        .filter(|&&d| d > Duration::from_millis(10))
        .count();
    println!("Offline PCM + DSP, 480 stereo frames at 48000 Hz: blocks={blocks}, p50={:?}, p95={:?}, p99={:?}, max={:?}, over_10ms={late}, allocations=0, underruns=0",
        durations[blocks/2], durations[blocks*95/100], durations[blocks*99/100], durations[blocks-1]);
}

#[test]
fn resampling_preserves_duration_and_channel_isolation() {
    use rodio::{buffer::SamplesBuffer, source::UniformSourceIterator};
    for (input, target) in [(44_100u32, 48_000u32), (48_000, 44_100)] {
        let mut values = Vec::with_capacity(input as usize * 2);
        for n in 0..input {
            let phase = std::f32::consts::TAU * 500.0 * n as f32 / input as f32;
            values.extend([phase.sin() * 0.25, 0.0]);
        }
        let source = SamplesBuffer::new(2, input, values);
        let converted: Vec<_> = UniformSourceIterator::<_, f32>::new(source, 2, target).collect();
        assert_eq!(converted.len() % 2, 0);
        assert!((converted.len() / 2).abs_diff(target as usize) <= 2);
        let mut error = 0.0f64;
        for (index, frame) in converted
            .as_chunks::<2>()
            .0
            .iter()
            .take(target as usize - 2)
            .enumerate()
        {
            assert_eq!(frame[1], 0.0);
            let ideal = (std::f64::consts::TAU * 500.0 * index as f64 / target as f64).sin() * 0.25;
            error += (frame[0] as f64 - ideal).powi(2);
        }
        let rms = (error / (target - 2) as f64).sqrt();
        assert!(rms < 0.001, "{input} -> {target}: RMS error {rms}");
    }
}

#[test]
fn gapless_handoff_reclaims_the_old_ring_off_the_render_thread() {
    use ytmd_audio::decoder::DecodeControl;
    use ytmd_audio::gapless::GaplessQueued;
    let source = |sample: f32| {
        let (mut producer, consumer) = pcm_ring_buffer(256);
        assert_eq!(producer.push_slice(&[sample, -sample]), 2);
        let control = Arc::new(DecodeControl {
            cancel: Default::default(),
            seek: Default::default(),
            seek_base_ms: Default::default(),
            played_samples: Default::default(),
            underrun_samples: Default::default(),
            sample_rate: 48_000,
            channels: 2,
            active: Default::default(),
            eof_reached: Arc::new(AtomicBool::new(true)),
            decode_error: Default::default(),
        });
        let pcm = PcmStreamSource::new(
            consumer,
            2,
            48_000,
            control.active.clone(),
            control.seek.clone(),
            control.played_samples.clone(),
            control.underrun_samples.clone(),
        );
        (pcm, control)
    };
    let (current, _control) = source(0.125);
    let (next, control) = source(0.25);
    let slot = GaplessSlot::new();
    let (tx, rx) = crossbeam_channel::bounded(1);
    let store = ytmd_core::PlayerStateStore::new(80, false);
    slot.stage(GaplessQueued {
        token: store.gapless_token(1, 0, store.queue_revision(), Default::default(), 0),
        generation: 1,
        video_id: "next".into(),
        source: next,
        control,
    });
    let mut render = GaplessChainSource::new(current, slot, Some(tx)).with_dsp(SharedDsp::new());
    assert_eq!(render.next(), Some(0.125));
    assert_eq!(render.next(), Some(-0.125));
    let allocation = allocation_counter::measure(|| {
        assert_eq!(render.next(), Some(0.25));
        assert_eq!(render.next(), Some(-0.25));
    });
    assert_eq!(allocation.count_total, 0);
    assert_eq!(allocation.count_current, 0, "render thread released memory");
    assert_eq!(rx.try_recv().unwrap().video_id, "next");
}
