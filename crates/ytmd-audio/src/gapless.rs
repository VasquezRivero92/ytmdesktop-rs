use crate::decoder::{DecodeControl, PcmStreamSource};
use crossbeam_channel::{self as channel, Receiver, Sender};
use rodio::Source;
use std::sync::Arc;
use std::time::Duration;

pub struct GaplessQueued {
    pub generation: u64,
    pub video_id: String,
    pub source: PcmStreamSource,
    pub control: Arc<DecodeControl>,
}

pub struct GaplessTransition {
    pub generation: u64,
    pub video_id: String,
    pub control: Arc<DecodeControl>,
}

/// Lock-free single-item slot for staging the next compatible PCM stream.
/// Never blocks or fails due to mutex contention in the audio callback.
#[derive(Clone)]
pub struct GaplessSlot {
    tx: Sender<GaplessQueued>,
    rx: Receiver<GaplessQueued>,
}

impl Default for GaplessSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl GaplessSlot {
    pub fn new() -> Self {
        let (tx, rx) = channel::bounded(1);
        Self { tx, rx }
    }

    /// Stages a new next track, cancelling any previously staged track.
    pub fn stage(&self, queued: GaplessQueued) {
        self.clear();
        if let Err(err) = self.tx.try_send(queued) {
            err.into_inner().control.cancel();
        }
    }

    /// Clears and cancels any staged next track.
    pub fn clear(&self) {
        while let Ok(old) = self.rx.try_recv() {
            old.control.cancel();
        }
    }

    pub fn has_staged(&self) -> bool {
        !self.rx.is_empty()
    }

    fn try_take_compatible(&self, rate: u32, channels: u16) -> Option<GaplessQueued> {
        let queued = self.rx.try_recv().ok()?;
        if queued.source.rate_hz() == rate && queued.source.channel_count() == channels {
            Some(queued)
        } else {
            // Incompatible format: put back for caller/fallback or cancel if slot was refilled.
            if let Err(err) = self.tx.try_send(queued) {
                err.into_inner().control.cancel();
            }
            None
        }
    }
}

/// Chains compatible PCM streams back-to-back with zero inserted silence frames.
pub struct GaplessChainSource {
    current: PcmStreamSource,
    next_slot: GaplessSlot,
    transition_tx: Option<Sender<GaplessTransition>>,
}

impl GaplessChainSource {
    pub fn new(
        current: PcmStreamSource,
        next_slot: GaplessSlot,
        transition_tx: Option<Sender<GaplessTransition>>,
    ) -> Self {
        Self {
            current,
            next_slot,
            transition_tx,
        }
    }

    fn try_advance_next(&mut self) -> bool {
        let Some(queued) = self
            .next_slot
            .try_take_compatible(self.current.rate_hz(), self.current.channel_count())
        else {
            return false;
        };
        self.current = queued.source;
        if let Some(ref tx) = self.transition_tx {
            let _ = tx.try_send(GaplessTransition {
                generation: queued.generation,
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
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
    use std::sync::Mutex;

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
            let next_slot = GaplessSlot::new();
            next_slot.stage(GaplessQueued {
                generation: 7,
                video_id: "track_b".to_string(),
                source: src_b,
                control: ctrl_b,
            });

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
            assert_eq!(transition.generation, 7);
            assert_eq!(transition.video_id, "track_b");
        }
    }

    #[test]
    fn gapless_chain_rejects_mismatched_sample_rate() {
        let a_samples = vec![0.25_f32; 64];
        let b_samples = vec![0.75_f32; 64];
        let (src_a, _) = make_test_source(&a_samples, 44_100, 2);
        let (src_b, ctrl_b) = make_test_source(&b_samples, 48_000, 2);

        let next_slot = GaplessSlot::new();
        next_slot.stage(GaplessQueued {
            generation: 1,
            video_id: "track_b".to_string(),
            source: src_b,
            control: ctrl_b,
        });

        let chain = GaplessChainSource::new(src_a, next_slot.clone(), None);
        let output: Vec<f32> = chain.collect();
        assert_eq!(output.len(), 64);
        assert!(next_slot.has_staged());
        next_slot.clear();
        assert!(!next_slot.has_staged());
    }

    #[test]
    fn gapless_slot_clear_and_replace_cancel_staged_decoders() {
        let (src_b, ctrl_b) = make_test_source(&[0.1_f32; 16], 48_000, 2);
        let (src_c, ctrl_c) = make_test_source(&[0.2_f32; 16], 48_000, 2);

        let slot = GaplessSlot::new();
        slot.stage(GaplessQueued {
            generation: 1,
            video_id: "b".to_string(),
            source: src_b,
            control: ctrl_b.clone(),
        });
        assert!(!ctrl_b.cancel.load(Ordering::Acquire));

        slot.stage(GaplessQueued {
            generation: 2,
            video_id: "c".to_string(),
            source: src_c,
            control: ctrl_c.clone(),
        });
        assert!(ctrl_b.cancel.load(Ordering::Acquire));
        assert!(!ctrl_c.cancel.load(Ordering::Acquire));

        slot.clear();
        assert!(ctrl_c.cancel.load(Ordering::Acquire));
        assert!(!slot.has_staged());
    }
}
