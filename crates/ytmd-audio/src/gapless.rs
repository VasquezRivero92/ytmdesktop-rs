use crate::decoder::{DecodeControl, PcmStreamSource};
use crossbeam_channel::{self as channel, Receiver, Sender};
use rodio::Source;
use std::sync::Arc;
use std::time::Duration;

pub struct GaplessQueued {
    pub token: ytmd_core::store::GaplessToken,
    pub generation: u64,
    pub video_id: String,
    pub source: PcmStreamSource,
    pub control: Arc<DecodeControl>,
}

pub struct GaplessTransition {
    // Keep the old ring alive until the engine worker drains the notification.
    retired: PcmStreamSource,
    pub token: ytmd_core::store::GaplessToken,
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

    pub fn with_dsp(self, shared: crate::dsp::SharedDsp) -> crate::dsp::DspSource<Self> {
        crate::dsp::DspSource::new(self, shared).with_underrun_check(Self::is_starved)
    }

    fn is_starved(&self) -> bool {
        self.current.is_starved()
    }

    fn try_advance_next(&mut self) -> bool {
        let Some(queued) = self
            .next_slot
            .try_take_compatible(self.current.rate_hz(), self.current.channel_count())
        else {
            return false;
        };
        if !queued.source.has_buffered_frame()
            || !queued.token.is_current()
            || queued.generation != queued.token.generation
            || queued
                .control
                .cancel
                .load(std::sync::atomic::Ordering::Acquire)
        {
            queued.control.cancel();
            return false;
        }
        let retired = std::mem::replace(&mut self.current, queued.source);
        if let Some(ref tx) = self.transition_tx {
            if let Err(err) = tx.try_send(GaplessTransition {
                retired,
                token: queued.token,
                generation: queued.generation,
                video_id: queued.video_id,
                control: queued.control,
            }) {
                let rejected = err.into_inner();
                rejected.control.cancel();
                self.current = rejected.retired;
                return false;
            }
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
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
        let seek = Arc::new(crate::decoder::SeekSignal::default());
        let played = Arc::new(AtomicU64::new(0));
        let underruns = Arc::new(AtomicU64::new(0));
        let control = Arc::new(DecodeControl {
            cancel: Arc::new(AtomicBool::new(false)),
            seek: seek.clone(),
            seek_base_ms: Arc::new(AtomicU64::new(0)),
            played_samples: played.clone(),
            underrun_samples: underruns.clone(),
            sample_rate: rate,
            channels,
            active: active.clone(),
            eof_reached: Arc::new(AtomicBool::new(true)),
            decode_error: Arc::new(Mutex::new(None)),
        });
        let source = PcmStreamSource::new(cons, channels, rate, active, seek, played, underruns);
        (source, control)
    }

    fn queue_item(id: &str, title: &str) -> ytmd_core::PlayerQueueItem {
        ytmd_core::PlayerQueueItem {
            video_id: id.into(),
            title: title.into(),
            author: "test".into(),
            duration: "0:01".into(),
            duration_seconds: 1,
            selected: false,
            thumbnails: vec![],
            album: None,
            album_id: None,
            channel_id: None,
            counterparts: None,
        }
    }

    #[tokio::test]
    async fn gapless_duplicates_match_pcm_to_one_atomic_playback_snapshot() {
        use ytmd_core::{PlayerEvent, PlayerStateStore, VideoState};
        let store = PlayerStateStore::new(80, false);
        store
            .set_queue_items(
                vec![
                    queue_item("A", "first"),
                    queue_item("B", "middle"),
                    queue_item("A", "last"),
                ],
                1,
            )
            .await;
        store.set_progress(0.8).await;
        store.set_track_state(VideoState::Playing).await;
        let before = store.playback_generation();
        let token = store.gapless_token(9, 2, store.queue_revision(), Default::default(), 0);
        let (current, _) = make_test_source(&[0.25, -0.25], 48_000, 2);
        let (next, control) = make_test_source(&[0.5, -0.5], 48_000, 2);
        let slot = GaplessSlot::new();
        let (tx, rx) = channel::bounded(1);
        slot.stage(GaplessQueued {
            generation: 9,
            token,
            video_id: "A".into(),
            source: next,
            control,
        });
        let mut chain = GaplessChainSource::new(current, slot, Some(tx));
        assert_eq!(chain.by_ref().take(2).collect::<Vec<_>>(), [0.25, -0.25]);
        assert!(rx.is_empty());
        assert_eq!(chain.collect::<Vec<_>>(), [0.5, -0.5]);
        let event = rx.try_recv().unwrap();
        let mut events = store.subscribe();
        let (idx, details) = store
            .try_promote_gapless_next(&event.video_id, &event.token)
            .await
            .unwrap();
        assert_eq!((idx, details.title.as_str()), (2, "last"));
        assert_eq!(store.playback_generation(), before + 1);
        let PlayerEvent::StateChanged(state) = events.try_recv().unwrap() else {
            panic!("expected state snapshot")
        };
        assert_eq!(state.queue.unwrap().selected_item_index, 2);
        assert_eq!(state.video_details.unwrap().title, "last");
        assert_eq!(state.video_progress, 0.0);
        assert_eq!(state.track_state, VideoState::Playing);
        assert!(matches!(events.try_recv(), Ok(PlayerEvent::NewPlayback(v)) if v.title == "last"));
        assert!(store
            .try_promote_gapless_next(&event.video_id, &event.token)
            .await
            .is_none());
        assert!(events.is_empty());
    }

    #[tokio::test]
    async fn gapless_never_renders_a_reordered_or_invalidated_duplicate() {
        for reorder in [true, false] {
            let store = ytmd_core::PlayerStateStore::new(80, false);
            store
                .set_queue_items(
                    vec![
                        queue_item("B", "current"),
                        queue_item("A", "one"),
                        queue_item("A", "two"),
                    ],
                    0,
                )
                .await;
            let epoch = Arc::new(AtomicU64::new(0));
            let token = store.gapless_token(8, 1, store.queue_revision(), epoch.clone(), 0);
            let (current, _) = make_test_source(&[0.1, -0.1], 44_100, 2);
            let (next, control) = make_test_source(&[0.9, -0.9], 44_100, 2);
            let slot = GaplessSlot::new();
            let (tx, rx) = channel::bounded(1);
            slot.stage(GaplessQueued {
                generation: 8,
                token,
                video_id: "A".into(),
                source: next,
                control: control.clone(),
            });
            let mut chain = GaplessChainSource::new(current, slot, Some(tx));
            assert_eq!(chain.next(), Some(0.1));
            if reorder {
                store.move_in_queue(2, 1).await;
            } else {
                epoch.fetch_add(1, Ordering::AcqRel);
            }
            assert_eq!(chain.next(), Some(-0.1));
            assert_eq!(chain.next(), None);
            assert!(rx.is_empty());
            assert!(control.cancel.load(Ordering::Acquire));
            assert_eq!(
                store.get_state().await.queue.unwrap().selected_item_index,
                0
            );
        }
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
                token: ytmd_core::PlayerStateStore::new(80, false).gapless_token(
                    7,
                    0,
                    0,
                    Default::default(),
                    0,
                ),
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
    fn gapless_does_not_announce_empty_or_unreportable_audio() {
        for ready in [false, true] {
            let (current, _) = make_test_source(&[0.25, -0.25], 48_000, 2);
            let samples: &[f32] = if ready { &[0.5, -0.5] } else { &[] };
            let (source, control) = make_test_source(samples, 48_000, 2);
            let store = ytmd_core::PlayerStateStore::new(80, false);
            let slot = GaplessSlot::new();
            slot.stage(GaplessQueued {
                token: store.gapless_token(1, 0, store.queue_revision(), Default::default(), 0),
                generation: 1,
                video_id: "next".into(),
                source,
                control: control.clone(),
            });
            // For the ready source a rendezvous channel simulates a busy receiver.
            let (tx, rx) = channel::bounded(if ready { 0 } else { 1 });
            let chain = GaplessChainSource::new(current, slot, Some(tx));
            assert_eq!(chain.collect::<Vec<_>>(), [0.25, -0.25]);
            assert!(rx.is_empty());
            assert!(control.cancel.load(Ordering::Acquire));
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
            token: ytmd_core::PlayerStateStore::new(80, false).gapless_token(
                1,
                0,
                0,
                Default::default(),
                0,
            ),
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
            token: ytmd_core::PlayerStateStore::new(80, false).gapless_token(
                1,
                0,
                0,
                Default::default(),
                0,
            ),
            generation: 1,
            video_id: "b".to_string(),
            source: src_b,
            control: ctrl_b.clone(),
        });
        assert!(!ctrl_b.cancel.load(Ordering::Acquire));

        slot.stage(GaplessQueued {
            token: ytmd_core::PlayerStateStore::new(80, false).gapless_token(
                2,
                0,
                0,
                Default::default(),
                0,
            ),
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
