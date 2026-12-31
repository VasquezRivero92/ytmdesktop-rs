use crate::decoder::{DecodeControl, PcmStreamSource};
use crossbeam_channel::Sender;
use rodio::Source;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct GaplessQueued {
    pub video_id: String,
    pub source: PcmStreamSource,
    pub control: Arc<DecodeControl>,
}

pub struct GaplessTransition {
    pub video_id: String,
    pub control: Arc<DecodeControl>,
}

/// Chains compatible PCM streams back-to-back with zero inserted silence frames.
pub struct GaplessChainSource {
    current: PcmStreamSource,
    next_slot: Arc<Mutex<Option<GaplessQueued>>>,
    transition_tx: Option<Sender<GaplessTransition>>,
}

impl GaplessChainSource {
    pub fn new(
        current: PcmStreamSource,
        next_slot: Arc<Mutex<Option<GaplessQueued>>>,
        transition_tx: Option<Sender<GaplessTransition>>,
    ) -> Self {
        Self {
            current,
            next_slot,
            transition_tx,
        }
    }

    fn try_advance_next(&mut self) -> bool {
        let Ok(mut guard) = self.next_slot.try_lock() else {
            return false;
        };
        let Some(queued) = guard.as_ref() else {
            return false;
        };
        if queued.source.rate_hz() != self.current.rate_hz()
            || queued.source.channel_count() != self.current.channel_count()
        {
            return false;
        }
        let queued = guard.take().expect("checked above");
        self.current = queued.source;
        if let Some(ref tx) = self.transition_tx {
            let _ = tx.try_send(GaplessTransition {
                video_id: queued.video_id,
                control: queued.control,
            });
        }
        true
    }
}

impl Iterator for GaplessChainSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(sample) = self.current.next() {
            return Some(sample);
        }
        if self.try_advance_next() {
            return self.current.next();
        }
        None
    }
}

impl Source for GaplessChainSource {
    fn current_frame_len(&self) -> Option<usize> {
        self.current.current_frame_len()
    }

    fn channels(&self) -> u16 {
        self.current.channel_count()
    }

    fn sample_rate(&self) -> u32 {
        self.current.rate_hz()
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring_buffer::pcm_ring_buffer;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64};

    fn make_test_source(
        samples: &[f32],
        rate: u32,
        channels: u16,
    ) -> (PcmStreamSource, Arc<DecodeControl>) {
        let (mut prod, cons) = pcm_ring_buffer(samples.len().max(256));
        let pushed = prod.push_slice(samples);
        assert_eq!(pushed, samples.len());
        let active = Arc::new(AtomicBool::new(false));
        let flush = Arc::new(AtomicBool::new(false));
        let played = Arc::new(AtomicU64::new(0));
        let underruns = Arc::new(AtomicU64::new(0));
        let control = Arc::new(DecodeControl {
            cancel: Arc::new(AtomicBool::new(false)),
            flush: flush.clone(),
            seek_ms: Arc::new(AtomicI64::new(-1)),
            seek_base_ms: Arc::new(AtomicU64::new(0)),
            played_samples: played.clone(),
            underrun_samples: underruns.clone(),
            sample_rate: rate,
            channels,
            active: active.clone(),
            eof_reached: Arc::new(AtomicBool::new(true)),
            decode_error: Arc::new(Mutex::new(None)),
        });
        let source = PcmStreamSource::new(cons, channels, rate, active, flush, played, underruns);
        (source, control)
    }

    #[test]
    fn gapless_chain_44100_stereo_and_48000_mono_zero_inserted_frames() {
        for (rate, channels) in [(44_100u32, 2u16), (48_000u32, 1u16)] {
            let frames_a = 100usize;
            let frames_b = 100usize;
            let a_samples: Vec<f32> = (0..frames_a * channels as usize)
                .map(|i| ((i + 1) as f32) * 0.001)
                .collect();
            let b_samples: Vec<f32> = (0..frames_b * channels as usize)
                .map(|i| ((frames_a * channels as usize + i + 1) as f32) * 0.001)
                .collect();

            let (src_a, _) = make_test_source(&a_samples, rate, channels);
            let (src_b, ctrl_b) = make_test_source(&b_samples, rate, channels);

            let (tx, rx) = crossbeam_channel::bounded(4);
            let next_slot = Arc::new(Mutex::new(Some(GaplessQueued {
                video_id: "track_b".to_string(),
                source: src_b,
                control: ctrl_b,
            })));

            let chain = GaplessChainSource::new(src_a, next_slot, Some(tx));
            let output: Vec<f32> = chain.collect();

            assert_eq!(output.len(), (frames_a + frames_b) * channels as usize);
            for (idx, &val) in output.iter().enumerate() {
                let expected = ((idx + 1) as f32) * 0.001;
                assert!(
                    (val - expected).abs() < 1e-6,
                    "gap/mismatch at sample {idx}"
                );
            }
            let transition = rx.try_recv().expect("expected gapless transition event");
            assert_eq!(transition.video_id, "track_b");
        }
    }

    #[test]
    fn gapless_chain_rejects_mismatched_sample_rate() {
        let a_samples = vec![0.25_f32; 64];
        let b_samples = vec![0.75_f32; 64];
        let (src_a, _) = make_test_source(&a_samples, 44_100, 2);
        let (src_b, ctrl_b) = make_test_source(&b_samples, 48_000, 2);

        let next_slot = Arc::new(Mutex::new(Some(GaplessQueued {
            video_id: "track_b".to_string(),
            source: src_b,
            control: ctrl_b,
        })));

        let chain = GaplessChainSource::new(src_a, next_slot.clone(), None);
        let output: Vec<f32> = chain.collect();
        assert_eq!(output.len(), 64);
        assert!(next_slot.lock().unwrap().is_some());
    }
}
