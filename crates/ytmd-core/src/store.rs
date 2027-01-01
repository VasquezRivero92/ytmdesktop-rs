use crate::commands::PlayerEvent;
use crate::models::{
    LikeStatus, PlayerQueueItem, PlayerState, RepeatMode, VideoDetails, VideoState,
};
use rand::seq::SliceRandom;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

pub fn volume_to_amplitude(volume_0_100: u8, ratio_volume: bool) -> f32 {
    let clamped = volume_0_100.min(100) as f32 / 100.0;
    if clamped <= 0.0 {
        return 0.0;
    }
    if ratio_volume {
        // Perceptual exponential/logarithmic curve so low volumes are granular
        clamped.powf(2.2)
    } else {
        clamped
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LikeMutationToken {
    pub video_id: String,
    pub generation: u64,
    pub revision: u64,
    pub previous: LikeStatus,
    pub optimistic: LikeStatus,
}

/// A queue position identifies a single occurrence only within its revision.
#[derive(Clone, Debug)]
pub struct GaplessToken {
    pub generation: u64,
    index: usize,
    revision: u64,
    playback: Arc<AtomicU64>,
    expected_playback: u64,
    queue: Arc<AtomicU64>,
    epoch: Arc<AtomicU64>,
    expected_epoch: u64,
}

impl GaplessToken {
    pub fn is_current(&self) -> bool {
        self.queue.load(Ordering::Acquire) == self.revision
            && self.playback.load(Ordering::Acquire) == self.expected_playback
            && self.epoch.load(Ordering::Acquire) == self.expected_epoch
    }
}

#[derive(Clone)]
pub struct PlayerStateStore {
    state: Arc<RwLock<PlayerState>>,
    tx: broadcast::Sender<PlayerEvent>,
    playback_generation: Arc<AtomicU64>,
    like_revision: Arc<AtomicU64>,
    queue_rev: Arc<AtomicU64>,
}

impl PlayerStateStore {
    pub fn new(initial_volume: u8, initial_muted: bool) -> Self {
        let (tx, _) = broadcast::channel(128);
        let state = PlayerState {
            volume: initial_volume.min(100),
            muted: initial_muted,
            ..Default::default()
        };
        Self {
            state: Arc::new(RwLock::new(state)),
            tx,
            playback_generation: Arc::new(AtomicU64::new(0)),
            like_revision: Arc::new(AtomicU64::new(0)),
            queue_rev: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn playback_generation(&self) -> u64 {
        self.playback_generation.load(Ordering::Acquire)
    }

    pub fn queue_revision(&self) -> u64 {
        self.queue_rev.load(Ordering::Acquire)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.tx.subscribe()
    }

    pub fn emit(&self, event: PlayerEvent) {
        let _ = self.tx.send(event);
    }

    pub async fn get_state(&self) -> PlayerState {
        self.state.read().await.clone()
    }

    pub fn blocking_get_state(&self) -> PlayerState {
        self.state.blocking_read().clone()
    }

    pub async fn near_end(&self, position: f64, lead: f64) -> bool {
        let state = self.state.read().await;
        state.video_details.as_ref().is_some_and(|v| {
            v.duration_seconds > 20 && !v.is_live && v.duration_seconds as f64 - position <= lead
        })
    }

    pub async fn track_state(&self) -> VideoState {
        self.state.read().await.track_state
    }

    pub async fn update<F>(&self, f: F) -> PlayerState
    where
        F: FnOnce(&mut PlayerState),
    {
        let snapshot = {
            let mut guard = self.state.write().await;
            // Keep a weak reference so Arc::make_mut cannot edit the queue in place.
            let previous = guard.queue.as_ref().map(Arc::downgrade);
            let prev_queue_ptr = previous.as_ref().map(std::sync::Weak::as_ptr);
            f(&mut guard);
            let new_queue_ptr = guard.queue.as_ref().map(Arc::as_ptr);
            if prev_queue_ptr != new_queue_ptr {
                self.queue_rev.fetch_add(1, Ordering::AcqRel);
            }
            guard.clone()
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot.clone()));
        snapshot
    }

    pub async fn try_update<F>(&self, f: F) -> Option<PlayerState>
    where
        F: FnOnce(&mut PlayerState) -> bool,
    {
        let snapshot = {
            let mut guard = self.state.write().await;
            // Keep a weak reference so Arc::make_mut cannot edit the queue in place.
            let previous = guard.queue.as_ref().map(Arc::downgrade);
            let prev_queue_ptr = previous.as_ref().map(std::sync::Weak::as_ptr);
            if !f(&mut guard) {
                return None;
            }
            let new_queue_ptr = guard.queue.as_ref().map(Arc::as_ptr);
            if prev_queue_ptr != new_queue_ptr {
                self.queue_rev.fetch_add(1, Ordering::AcqRel);
            }
            guard.clone()
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot.clone()));
        Some(snapshot)
    }

    pub async fn set_track(
        &self,
        details: VideoDetails,
        playlist_id: Option<String>,
    ) -> PlayerState {
        let details_clone = details.clone();
        let snapshot = {
            let mut guard = self.state.write().await;
            self.playback_generation.fetch_add(1, Ordering::AcqRel);
            guard.video_details = Some(details);
            guard.playlist_id = playlist_id;
            guard.video_progress = 0.0;
            guard.has_full_metadata = true;
            guard.track_state = VideoState::Buffering;
            guard.clone()
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot.clone()));
        let _ = self.tx.send(PlayerEvent::NewPlayback(details_clone));
        snapshot
    }

    pub async fn set_track_state(&self, track_state: VideoState) -> PlayerState {
        self.update(|s| {
            s.track_state = track_state;
        })
        .await
    }

    pub async fn set_audio_quality(&self, quality: Option<String>) -> PlayerState {
        self.update(|s| {
            s.audio_quality = quality;
        })
        .await
    }

    pub async fn set_progress(&self, progress: f64) {
        let snapshot = {
            let mut guard = self.state.write().await;
            if (guard.video_progress - progress).abs() < 0.2 {
                return;
            }
            guard.video_progress = progress;
            guard.clone()
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot));
    }

    pub async fn set_volume(&self, volume: u8) -> PlayerState {
        let clamped = volume.min(100);
        self.update(|s| {
            s.volume = clamped;
        })
        .await
    }

    pub async fn set_muted(&self, muted: bool) -> PlayerState {
        self.update(|s| {
            s.muted = muted;
        })
        .await
    }

    pub async fn set_like_status(&self, like_status: LikeStatus) -> PlayerState {
        self.update(|s| {
            if let Some(details) = s.video_details.as_mut() {
                details.like_status = like_status;
            }
        })
        .await
    }

    pub async fn begin_like_mutation(&self, next: LikeStatus) -> Option<LikeMutationToken> {
        let (token, snapshot) = {
            let mut guard = self.state.write().await;
            let details = guard.video_details.as_mut()?;
            let previous = details.like_status;
            let video_id = details.id.clone();
            details.like_status = next;
            let generation = self.playback_generation.load(Ordering::Acquire);
            let revision = self.like_revision.fetch_add(1, Ordering::AcqRel) + 1;
            let token = LikeMutationToken {
                video_id,
                generation,
                revision,
                previous,
                optimistic: next,
            };
            (token, guard.clone())
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot));
        Some(token)
    }

    pub async fn begin_toggle_like(&self, target: LikeStatus) -> Option<LikeMutationToken> {
        let (token, snapshot) = {
            let mut guard = self.state.write().await;
            let details = guard.video_details.as_mut()?;
            let previous = details.like_status;
            let next = if previous == target {
                LikeStatus::Indifferent
            } else {
                target
            };
            let video_id = details.id.clone();
            details.like_status = next;
            let generation = self.playback_generation.load(Ordering::Acquire);
            let revision = self.like_revision.fetch_add(1, Ordering::AcqRel) + 1;
            let token = LikeMutationToken {
                video_id,
                generation,
                revision,
                previous,
                optimistic: next,
            };
            (token, guard.clone())
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot));
        Some(token)
    }

    pub async fn rollback_like_mutation(&self, token: &LikeMutationToken) -> bool {
        let snapshot = {
            let mut guard = self.state.write().await;
            if self.playback_generation.load(Ordering::Acquire) != token.generation {
                return false;
            }
            if self.like_revision.load(Ordering::Acquire) != token.revision {
                return false;
            }
            let Some(details) = guard.video_details.as_mut() else {
                return false;
            };
            if details.id != token.video_id || details.like_status != token.optimistic {
                return false;
            }
            details.like_status = token.previous;
            guard.clone()
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot));
        true
    }

    pub async fn set_queue_items(
        &self,
        items: Vec<PlayerQueueItem>,
        selected_index: usize,
    ) -> PlayerState {
        self.update(|s| {
            let mut queue = s.queue.take().map(Arc::unwrap_or_clone).unwrap_or_default();
            queue.items = items;
            queue.original_positions.clear();
            queue.shuffle_enabled = false;
            queue.selected_item_index = selected_index.min(queue.items.len().saturating_sub(1));
            for (idx, item) in queue.items.iter_mut().enumerate() {
                item.selected = idx == queue.selected_item_index;
            }
            s.queue = Some(Arc::new(queue));
        })
        .await
    }

    pub async fn add_to_queue(&self, item: PlayerQueueItem, index: usize) -> PlayerState {
        self.update(|s| {
            let queue = Arc::make_mut(s.queue.get_or_insert_with(Default::default));
            let insert_idx = index.min(queue.items.len());
            if queue.shuffle_enabled {
                queue.original_positions.push(queue.items.len());
                queue.original_positions[insert_idx..].rotate_right(1);
            }
            queue.items.insert(insert_idx, item);

            if insert_idx <= queue.selected_item_index && queue.items.len() > 1 {
                queue.selected_item_index += 1;
            }
            for (i, it) in queue.items.iter_mut().enumerate() {
                it.selected = i == queue.selected_item_index;
            }
        })
        .await
    }

    pub async fn remove_from_queue(&self, index: usize) -> PlayerState {
        self.update(|s| {
            if let Some(queue) = s.queue.as_mut().map(Arc::make_mut) {
                if index < queue.items.len() {
                    queue.items.remove(index);
                    if index < queue.original_positions.len() {
                        let removed = queue.original_positions.remove(index);
                        for pos in &mut queue.original_positions {
                            if *pos > removed {
                                *pos -= 1;
                            }
                        }
                    }
                    if index < queue.selected_item_index {
                        queue.selected_item_index -= 1;
                    }
                    if queue.selected_item_index >= queue.items.len() && !queue.items.is_empty() {
                        queue.selected_item_index = queue.items.len() - 1;
                    }
                    for (idx, item) in queue.items.iter_mut().enumerate() {
                        item.selected = idx == queue.selected_item_index;
                    }
                }
            }
        })
        .await
    }

    pub async fn move_in_queue(&self, from_index: usize, to_index: usize) -> PlayerState {
        self.update(|s| {
            if let Some(queue) = s.queue.as_mut().map(Arc::make_mut) {
                if from_index < queue.items.len()
                    && to_index < queue.items.len()
                    && from_index != to_index
                {
                    if queue.original_positions.len() == queue.items.len() {
                        let pos = queue.original_positions.remove(from_index);
                        queue.original_positions.insert(to_index, pos);
                    }
                    let item = queue.items.remove(from_index);
                    queue.items.insert(to_index, item);
                    if queue.selected_item_index == from_index {
                        queue.selected_item_index = to_index;
                    } else if from_index < queue.selected_item_index
                        && to_index >= queue.selected_item_index
                    {
                        queue.selected_item_index -= 1;
                    } else if from_index > queue.selected_item_index
                        && to_index <= queue.selected_item_index
                    {
                        queue.selected_item_index += 1;
                    }
                    for (idx, it) in queue.items.iter_mut().enumerate() {
                        it.selected = idx == queue.selected_item_index;
                    }
                }
            }
        })
        .await
    }

    pub async fn set_repeat_mode(&self, mode: RepeatMode) -> PlayerState {
        self.update(|s| {
            let queue = Arc::make_mut(s.queue.get_or_insert_with(Default::default));
            queue.repeat_mode = mode;
        })
        .await
    }

    pub async fn cycle_repeat_mode(&self) -> PlayerState {
        self.update(|s| {
            let queue = Arc::make_mut(s.queue.get_or_insert_with(Default::default));
            queue.repeat_mode = match queue.repeat_mode {
                RepeatMode::None | RepeatMode::Unknown => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::None,
            };
        })
        .await
    }

    pub async fn toggle_shuffle(&self) -> PlayerState {
        self.update(|s| {
            let queue = Arc::make_mut(s.queue.get_or_insert_with(Default::default));
            queue.shuffle_enabled = !queue.shuffle_enabled;
            let mut pairs: Vec<_> = queue.items.drain(..).enumerate().collect();
            if queue.shuffle_enabled {
                if !pairs.is_empty() {
                    let idx = queue.selected_item_index.min(pairs.len() - 1);
                    pairs.swap(0, idx);
                    pairs[1..].shuffle(&mut rand::thread_rng());
                }
                queue.original_positions = pairs.iter().map(|p| p.0).collect();
            } else if queue.original_positions.len() == pairs.len() {
                pairs.sort_by_key(|p| queue.original_positions[p.0]);
                queue.original_positions.clear();
            }
            queue.selected_item_index = pairs
                .iter()
                .position(|p| p.0 == queue.selected_item_index)
                .unwrap_or(0);
            queue.items = pairs
                .into_iter()
                .enumerate()
                .map(|(i, (_, mut item))| {
                    item.selected = i == queue.selected_item_index;
                    item
                })
                .collect();
        })
        .await
    }

    pub async fn next_index(&self, manual: bool) -> Option<usize> {
        let guard = self.state.read().await;
        let queue = guard.queue.as_ref()?;
        if queue.items.is_empty() {
            return None;
        }
        if !manual && queue.repeat_mode == RepeatMode::One {
            return Some(queue.selected_item_index);
        }
        let next = queue.selected_item_index + 1;
        if next < queue.items.len() {
            Some(next)
        } else if queue.repeat_mode == RepeatMode::All {
            Some(0)
        } else {
            None
        }
    }

    pub async fn prev_index(&self) -> Option<usize> {
        let guard = self.state.read().await;
        let queue = guard.queue.as_ref()?;
        if queue.items.is_empty() {
            return None;
        }
        if queue.selected_item_index > 0 {
            Some(queue.selected_item_index - 1)
        } else if queue.repeat_mode == RepeatMode::All {
            Some(queue.items.len() - 1)
        } else {
            Some(0)
        }
    }

    pub async fn select_queue_index(&self, index: usize) -> Option<PlayerQueueItem> {
        let mut selected: Option<PlayerQueueItem> = None;
        self.update(|s| {
            if let Some(queue) = s.queue.as_mut().map(Arc::make_mut) {
                if index < queue.items.len() {
                    queue.selected_item_index = index;
                    for (idx, item) in queue.items.iter_mut().enumerate() {
                        item.selected = idx == index;
                    }
                    selected = Some(queue.items[index].clone());
                }
            }
        })
        .await;
        selected
    }

    pub fn gapless_token(
        &self,
        generation: u64,
        index: usize,
        revision: u64,
        epoch: Arc<AtomicU64>,
        expected_epoch: u64,
    ) -> GaplessToken {
        GaplessToken {
            generation,
            index,
            revision,
            playback: self.playback_generation.clone(),
            expected_playback: self.playback_generation(),
            queue: self.queue_rev.clone(),
            epoch,
            expected_epoch,
        }
    }

    /// Publish queue selection, track metadata and playback position in one snapshot.
    pub async fn try_promote_gapless_next(
        &self,
        expected_video_id: &str,
        token: &GaplessToken,
    ) -> Option<(usize, VideoDetails)> {
        let (index, details, snapshot) = {
            let mut guard = self.state.write().await;
            let next_idx = {
                let queue = guard.queue.as_ref()?;
                if queue.items.is_empty() {
                    return None;
                }
                if queue.repeat_mode == RepeatMode::One {
                    queue.selected_item_index
                } else {
                    let candidate = queue.selected_item_index + 1;
                    if candidate < queue.items.len() {
                        candidate
                    } else if queue.repeat_mode == RepeatMode::All {
                        0
                    } else {
                        return None;
                    }
                }
            };

            if next_idx != token.index
                || !Arc::ptr_eq(&token.queue, &self.queue_rev)
                || !token.is_current()
                || guard.queue.as_ref()?.items.get(next_idx)?.video_id != expected_video_id
            {
                return None;
            }

            let queue = Arc::make_mut(guard.queue.as_mut()?);
            let item = &queue.items[next_idx];
            let details = VideoDetails {
                id: item.video_id.clone(),
                title: item.title.clone(),
                author: item.author.clone(),
                album: item.album.clone(),
                album_id: item.album_id.clone(),
                channel_id: item.channel_id.clone().unwrap_or_default(),
                duration_seconds: item.duration_seconds,
                thumbnails: item.thumbnails.clone(),
                video_type: crate::VideoType::MusicAudio,
                like_status: LikeStatus::Unknown,
                is_live: false,
            };
            if !token.is_current() {
                return None;
            }
            queue.selected_item_index = next_idx;
            for (idx, item) in queue.items.iter_mut().enumerate() {
                item.selected = idx == next_idx;
            }
            self.queue_rev.fetch_add(1, Ordering::AcqRel);
            self.playback_generation.fetch_add(1, Ordering::AcqRel);
            guard.video_details = Some(details.clone());
            guard.video_progress = 0.0;
            guard.has_full_metadata = true;
            if guard.track_state != VideoState::Paused {
                guard.track_state = VideoState::Playing;
            }
            (next_idx, details, guard.clone())
        };
        let _ = self.tx.send(PlayerEvent::StateChanged(snapshot));
        let _ = self.tx.send(PlayerEvent::NewPlayback(details.clone()));
        Some((index, details))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Thumbnail, VideoType};

    fn make_item(id: &str) -> PlayerQueueItem {
        PlayerQueueItem {
            thumbnails: vec![Thumbnail {
                url: format!("https://example.com/{id}.jpg"),
                width: 120,
                height: 120,
            }],
            title: format!("Track {id}"),
            author: "Artist".into(),
            duration: "3:00".into(),
            duration_seconds: 180,
            selected: false,
            video_id: id.into(),
            album: None,
            album_id: None,
            channel_id: None,
            counterparts: None,
        }
    }

    #[test]
    fn volume_curve_behaves_correctly() {
        assert_eq!(volume_to_amplitude(0, true), 0.0);
        assert_eq!(volume_to_amplitude(100, true), 1.0);
        assert!(volume_to_amplitude(50, true) < volume_to_amplitude(50, false));
        assert!((volume_to_amplitude(50, false) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn config_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = crate::config::AppConfig::default();
        cfg.integrations.discord_presence_enabled = true;
        cfg.state.volume = 42;
        cfg.save_to_path(&path).unwrap();

        let loaded = crate::config::AppConfig::load_from_path(&path).unwrap();
        assert!(loaded.integrations.discord_presence_enabled);
        assert_eq!(loaded.state.volume, 42);
    }

    #[cfg(windows)]
    #[test]
    fn disk_config_excludes_secrets() {
        let mut cfg = crate::AppConfig::default();
        cfg.auth.youtube_cookie = Some("private-marker".into());
        cfg.auth.oauth_refresh_token = Some("private-marker".into());
        cfg.lastfm.api_secret = "private-marker".into();
        cfg.listenbrainz.user_token = "private-marker".into();
        assert!(!serde_json::to_string(&cfg)
            .unwrap()
            .contains("private-marker"));
    }
    #[tokio::test]
    async fn shuffle_restores_duplicates_and_keeps_selection() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_queue_items(vec![make_item("x"), make_item("a"), make_item("x")], 2)
            .await;
        store.toggle_shuffle().await;
        store.add_to_queue(make_item("new"), 0).await;
        store.move_in_queue(1, 2).await;
        let q = store.toggle_shuffle().await.queue.unwrap();
        assert_eq!(q.selected_item_index, 2);
        assert_eq!(
            q.items
                .iter()
                .map(|t| t.video_id.as_str())
                .collect::<Vec<_>>(),
            ["x", "a", "x", "new"]
        );
    }
    #[test]
    fn device_profiles_survive_reopen() {
        let mut cfg = crate::AppConfig::default();
        cfg.equalizer.bands_db[0] = 2.;
        cfg.switch_device(Some("Headphones".into()));
        cfg.equalizer.bands_db[0] = -4.;
        cfg.switch_device(None);
        assert_eq!(cfg.equalizer.bands_db[0], 2.);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        cfg.save_to_path(&path).unwrap();
        cfg.save_to_path(&path).unwrap();
        let mut cfg = crate::AppConfig::load_from_path(&path).unwrap();
        cfg.switch_device(Some("Headphones".into()));
        assert_eq!(cfg.equalizer.bands_db[0], -4.);
    }
    #[tokio::test]
    async fn queue_navigation_and_repeat() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_queue_items(vec![make_item("a"), make_item("b"), make_item("c")], 0)
            .await;

        assert_eq!(store.next_index(false).await, Some(1));
        store.select_queue_index(2).await;
        assert_eq!(store.next_index(false).await, None);

        store.set_repeat_mode(RepeatMode::All).await;
        assert_eq!(store.next_index(false).await, Some(0));

        store.set_repeat_mode(RepeatMode::One).await;
        assert_eq!(store.next_index(false).await, Some(2));
        assert_eq!(store.next_index(true).await, None);

        let selected = store.select_queue_index(1).await.unwrap();
        assert_eq!(selected.video_id, "b");
        let st = store.get_state().await;
        let q = st.queue.unwrap();
        assert_eq!(q.selected_item_index, 1);
        assert!(q.items[1].selected);
        assert!(!q.items[0].selected);
    }

    #[tokio::test]
    async fn video_state_serializes_as_integer() {
        let details = VideoDetails {
            album: Some("Album".into()),
            album_id: None,
            author: "Artist".into(),
            channel_id: "UC123".into(),
            duration_seconds: 200,
            thumbnails: vec![],
            title: "Song".into(),
            id: "vid1".into(),
            like_status: LikeStatus::Like,
            video_type: VideoType::MusicAudio,
            is_live: false,
        };
        let json = serde_json::to_value(&details).unwrap();
        assert_eq!(json["likeStatus"], 2);
        assert_eq!(json["videoType"], 0);
    }

    #[tokio::test]
    async fn progress_shares_queue_and_edits_preserve_old_snapshots() {
        let store = PlayerStateStore::new(80, false);
        let previous = store
            .set_queue_items(vec![make_item("a"); 1000], 0)
            .await
            .queue
            .unwrap();
        store.set_progress(10.).await;
        let current = store.get_state().await.queue.unwrap();
        assert!(std::sync::Arc::ptr_eq(&previous, &current));
        let updated = store.remove_from_queue(5).await.queue.unwrap();
        assert_eq!(previous.items.len(), 1000);
        assert_eq!(updated.items.len(), 999);
        assert!(!std::sync::Arc::ptr_eq(&previous, &updated));
    }
    #[tokio::test]
    async fn set_progress_emits_on_250ms_ticks() {
        let store = PlayerStateStore::new(80, false);
        let mut rx = store.subscribe();

        for pos in [0.25, 0.50, 0.75, 1.00] {
            store.set_progress(pos).await;
        }

        let mut emitted = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            if let PlayerEvent::StateChanged(st) = ev {
                emitted.push(st.video_progress);
            }
        }
        assert_eq!(emitted, vec![0.25, 0.50, 0.75, 1.00]);
    }

    fn make_video(id: &str, like_status: LikeStatus) -> VideoDetails {
        VideoDetails {
            album: None,
            album_id: None,
            author: "Artist".into(),
            channel_id: "UC1".into(),
            duration_seconds: 180,
            thumbnails: vec![],
            title: format!("Track {id}"),
            id: id.into(),
            like_status,
            video_type: VideoType::MusicAudio,
            is_live: false,
        }
    }

    #[tokio::test]
    async fn like_rollback_ignores_track_change_a_to_b() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_track(make_video("A", LikeStatus::Indifferent), None)
            .await;
        let token_a = store.begin_toggle_like(LikeStatus::Like).await.unwrap();

        // Switch to track B before A's network call fails
        store
            .set_track(make_video("B", LikeStatus::Like), None)
            .await;
        assert!(!store.rollback_like_mutation(&token_a).await);
        assert_eq!(
            store.get_state().await.video_details.unwrap().like_status,
            LikeStatus::Like
        );
    }

    #[tokio::test]
    async fn like_rollback_ignores_replayed_same_track_a_b_a() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_track(make_video("A", LikeStatus::Indifferent), None)
            .await;
        let token_a1 = store.begin_toggle_like(LikeStatus::Like).await.unwrap();

        // A -> B -> A: new instance of A has a higher playback_generation
        store
            .set_track(make_video("B", LikeStatus::Indifferent), None)
            .await;
        store
            .set_track(make_video("A", LikeStatus::Like), None)
            .await;

        assert!(!store.rollback_like_mutation(&token_a1).await);
        assert_eq!(
            store.get_state().await.video_details.unwrap().like_status,
            LikeStatus::Like
        );
    }

    #[tokio::test]
    async fn like_rollback_ignores_superseded_rapid_likes() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_track(make_video("A", LikeStatus::Indifferent), None)
            .await;
        let token1 = store.begin_toggle_like(LikeStatus::Like).await.unwrap();
        let token2 = store.begin_toggle_like(LikeStatus::Like).await.unwrap();
        assert_eq!(token2.optimistic, LikeStatus::Indifferent);

        // First request fails after second request already toggled back
        assert!(!store.rollback_like_mutation(&token1).await);
        assert_eq!(
            store.get_state().await.video_details.unwrap().like_status,
            LikeStatus::Indifferent
        );
    }

    #[tokio::test]
    async fn like_rollback_restores_matching_generation_and_revision() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_track(make_video("A", LikeStatus::Indifferent), None)
            .await;
        let token = store.begin_toggle_like(LikeStatus::Like).await.unwrap();
        assert_eq!(
            store.get_state().await.video_details.unwrap().like_status,
            LikeStatus::Like
        );

        assert!(store.rollback_like_mutation(&token).await);
        assert_eq!(
            store.get_state().await.video_details.unwrap().like_status,
            LikeStatus::Indifferent
        );
    }

    #[tokio::test]
    async fn state_machine_1000_seeded_sequences_preserve_queue_shuffle_repeat_and_like_invariants()
    {
        let mut rng: u64 = 0x5EED_CAFE_BEEF_1234;
        let mut next_u64 = || -> u64 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        for seq in 0..1000u64 {
            let store = PlayerStateStore::new(80, false);
            let initial_items: Vec<PlayerQueueItem> =
                (0..6).map(|i| make_item(&format!("t_{seq}_{i}"))).collect();
            store.set_queue_items(initial_items, 0).await;
            store
                .set_track(
                    make_video(&format!("t_{seq}_0"), LikeStatus::Indifferent),
                    None,
                )
                .await;

            for step in 0..12u64 {
                match next_u64() % 8 {
                    0 => {
                        let q_len = store
                            .get_state()
                            .await
                            .queue
                            .as_ref()
                            .map(|q| q.items.len())
                            .unwrap_or(0);
                        if q_len > 0 {
                            let idx = (next_u64() as usize) % q_len;
                            let sel = store.select_queue_index(idx).await.unwrap();
                            let st = store.get_state().await;
                            let q = st.queue.unwrap();
                            assert_eq!(q.selected_item_index, idx);
                            assert_eq!(q.items[idx].video_id, sel.video_id);
                            assert!(q.items[idx].selected);
                            assert_eq!(q.items.iter().filter(|i| i.selected).count(), 1);
                        }
                    }
                    1 => {
                        store.toggle_shuffle().await;
                    }
                    2 => {
                        store.cycle_repeat_mode().await;
                    }
                    3 => {
                        let q_len = store
                            .get_state()
                            .await
                            .queue
                            .as_ref()
                            .map(|q| q.items.len())
                            .unwrap_or(0);
                        let idx = if q_len == 0 {
                            0
                        } else {
                            (next_u64() as usize) % (q_len + 1)
                        };
                        store
                            .add_to_queue(make_item(&format!("add_{seq}_{step}")), idx)
                            .await;
                    }
                    4 => {
                        let q_len = store
                            .get_state()
                            .await
                            .queue
                            .as_ref()
                            .map(|q| q.items.len())
                            .unwrap_or(0);
                        if q_len > 1 {
                            let idx = (next_u64() as usize) % q_len;
                            store.remove_from_queue(idx).await;
                        }
                    }
                    5 => {
                        let q_len = store
                            .get_state()
                            .await
                            .queue
                            .as_ref()
                            .map(|q| q.items.len())
                            .unwrap_or(0);
                        if q_len > 1 {
                            let from = (next_u64() as usize) % q_len;
                            let to = (next_u64() as usize) % q_len;
                            store.move_in_queue(from, to).await;
                        }
                    }
                    6 => {
                        let _ = store.next_index((next_u64() & 1) == 0).await;
                        let _ = store.prev_index().await;
                    }
                    _ => {
                        if let Some(tok) = store.begin_toggle_like(LikeStatus::Like).await {
                            if (next_u64() % 3) == 0 {
                                let _ = store.rollback_like_mutation(&tok).await;
                            }
                        }
                    }
                }

                let st = store.get_state().await;
                if let Some(q) = st.queue {
                    if !q.items.is_empty() {
                        assert!(q.selected_item_index < q.items.len());
                        assert_eq!(q.items.iter().filter(|i| i.selected).count(), 1);
                    }
                }
            }
        }
    }

    fn sample_config_with_canary_secrets() -> crate::AppConfig {
        let mut cfg = crate::AppConfig::default();
        cfg.auth.youtube_cookie = Some("SAPISID=CANARY_COOKIE_001".to_string());
        cfg.auth.oauth_access_token = Some("CANARY_OAUTH_ACCESS_002".to_string());
        cfg.auth.oauth_refresh_token = Some("CANARY_OAUTH_REFRESH_003".to_string());
        cfg.auth.oauth_client_secret = "CANARY_CLIENT_SECRET_004".to_string();
        cfg.lastfm.api_secret = "CANARY_LASTFM_SECRET_005".to_string();
        cfg.lastfm.session_key = Some("CANARY_LASTFM_SESSION_006".to_string());
        cfg.listenbrainz.user_token = "CANARY_LB_TOKEN_007".to_string();
        cfg.integrations
            .companion_auth_tokens
            .push(crate::CompanionAuthToken {
                id: "1".to_string(),
                app_id: "remote".to_string(),
                app_name: "Remote".to_string(),
                token: "CANARY_COMPANION_TOKEN_008".to_string(),
            });
        cfg
    }

    const CANARY_SECRETS: [&str; 8] = [
        "CANARY_COOKIE_001",
        "CANARY_OAUTH_ACCESS_002",
        "CANARY_OAUTH_REFRESH_003",
        "CANARY_CLIENT_SECRET_004",
        "CANARY_LASTFM_SECRET_005",
        "CANARY_LASTFM_SESSION_006",
        "CANARY_LB_TOKEN_007",
        "CANARY_COMPANION_TOKEN_008",
    ];

    #[test]
    fn canary_secrets_never_appear_in_redacted_config_json() {
        let cfg = sample_config_with_canary_secrets();
        let json = cfg.to_redacted_json().unwrap();
        for canary in CANARY_SECRETS {
            assert!(
                !json.contains(canary),
                "canary secret leaked into redacted config: {canary}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn canary_secrets_never_appear_in_windows_disk_config_json() {
        let cfg = sample_config_with_canary_secrets();
        let json = serde_json::to_string_pretty(&cfg).unwrap();
        for canary in CANARY_SECRETS {
            assert!(
                !json.contains(canary),
                "canary secret leaked into Windows disk config: {canary}"
            );
        }
    }

    #[tokio::test]
    async fn gapless_rejects_reordered_duplicate_at_same_index() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_queue_items(vec![make_item("B"), make_item("A"), make_item("A")], 0)
            .await;
        let token = store.gapless_token(1, 1, store.queue_revision(), Default::default(), 0);
        store.move_in_queue(2, 1).await;
        assert!(!token.is_current());
        assert!(store.try_promote_gapless_next("A", &token).await.is_none());
        assert_eq!(
            store.get_state().await.queue.unwrap().selected_item_index,
            0
        );
    }

    #[tokio::test]
    async fn try_promote_gapless_next_validates_identity_before_mutating() {
        let store = PlayerStateStore::new(80, false);
        store
            .set_queue_items(vec![make_item("A"), make_item("B"), make_item("A")], 0)
            .await;
        let rev_before = store.queue_revision();

        let epoch = Arc::new(AtomicU64::new(0));
        let token = |idx| {
            store.gapless_token(
                7,
                idx,
                store.queue_revision(),
                epoch.clone(),
                epoch.load(Ordering::Acquire),
            )
        };
        let cleared = token(1);
        epoch.fetch_add(1, Ordering::AcqRel);
        assert!(store
            .try_promote_gapless_next("B", &cleared)
            .await
            .is_none());
        let stale = token(1);

        // Stale event for "C" must not mutate selection or queue_revision.
        assert!(store
            .try_promote_gapless_next("C", &token(1))
            .await
            .is_none());
        let st = store.get_state().await;
        assert_eq!(st.queue.as_ref().unwrap().selected_item_index, 0);
        assert!(st.queue.as_ref().unwrap().items[0].selected);
        assert!(!st.queue.as_ref().unwrap().items[1].selected);
        assert_eq!(store.queue_revision(), rev_before);

        // Stale event for duplicate "A" at index 2 must not jump over "B" at index 1.
        assert!(store
            .try_promote_gapless_next("A", &token(2))
            .await
            .is_none());
        assert_eq!(
            store
                .get_state()
                .await
                .queue
                .as_ref()
                .unwrap()
                .selected_item_index,
            0
        );

        // Matching next item "B" promotes atomically and bumps queue_revision.
        let (idx, item) = store
            .try_promote_gapless_next("B", &token(1))
            .await
            .unwrap();
        assert_eq!(idx, 1);
        assert_eq!(item.id, "B");
        assert!(store.queue_revision() > rev_before);

        assert!(!stale.is_current());
        // RepeatMode::One promotes index 1 ("B") again.
        store.set_repeat_mode(RepeatMode::One).await;
        let (idx_one, item_one) = store
            .try_promote_gapless_next("B", &token(1))
            .await
            .unwrap();
        assert_eq!(idx_one, 1);
        assert_eq!(item_one.id, "B");

        // Advance to index 2 ("A") with RepeatMode::All, then wrap to index 0 ("A").
        store.set_repeat_mode(RepeatMode::All).await;
        let (idx_two, _) = store
            .try_promote_gapless_next("A", &token(2))
            .await
            .unwrap();
        assert_eq!(idx_two, 2);
        assert!(store
            .try_promote_gapless_next("A", &token(2))
            .await
            .is_none());
        let (idx_wrap, _) = store
            .try_promote_gapless_next("A", &token(0))
            .await
            .unwrap();
        assert_eq!(idx_wrap, 0);
    }
}
