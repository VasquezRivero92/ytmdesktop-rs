use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc};
use tracing::{debug, info, warn};
use ytmd_core::{PlayerEvent, PlayerState, PlayerStateStore, VideoDetails, VideoState};

const DISCORD_CLIENT_ID: &str = "463151177836658699";
const DISCORD_MAX_STR_BYTES: usize = 128;
const DISCORD_MAX_IMAGE_BYTES: usize = 256;
const SEEK_DRIFT_THRESHOLD_SECS: i64 = 3;

pub struct DiscordPresenceHandle {
    stop_tx: mpsc::Sender<()>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SentActivity {
    video_id: String,
    title: String,
    author: String,
    album: Option<String>,
    thumb_url: Option<String>,
    duration_seconds: u64,
    track_state: VideoState,
    start_epoch_secs: i64,
}

impl DiscordPresenceHandle {
    pub fn start(store: PlayerStateStore) -> Self {
        let (stop_tx, mut stop_rx) = mpsc::channel::<()>(1);
        let mut events = store.subscribe();

        std::thread::Builder::new()
            .name("ytmd-discord-rpc".into())
            .spawn(move || {
                let mut client: Option<DiscordIpcClient> = None;
                let mut connected = false;
                let mut retries: u32 = 0;
                let mut last_sent: Option<SentActivity> = None;
                let mut last_cleared = false;
                let mut last_rpc_at = Instant::now() - Duration::from_secs(60);

                loop {
                    if stop_rx.try_recv().is_ok() {
                        if connected {
                            if let Some(ref mut c) = client {
                                let _ = c.clear_activity();
                                let _ = c.close();
                            }
                        }
                        break;
                    }

                    if !connected {
                        if client.is_none() {
                            match DiscordIpcClient::new(DISCORD_CLIENT_ID) {
                                Ok(c) => client = Some(c),
                                Err(e) => {
                                    warn!("Failed to create Discord IPC client: {e}");
                                    std::thread::sleep(Duration::from_secs(10));
                                    continue;
                                }
                            }
                        }

                        if let Some(ref mut c) = client {
                            match c.connect() {
                                Ok(_) => {
                                    connected = true;
                                    retries = 0;
                                    last_sent = None;
                                    last_cleared = false;
                                    info!("Connected to Discord Rich Presence");

                                    // Immediately sync current playback state on connect
                                    let current = store.blocking_get_state();
                                    if let Err(e) = sync_activity(
                                        c,
                                        &current,
                                        &mut last_sent,
                                        &mut last_cleared,
                                        &mut last_rpc_at,
                                    ) {
                                        warn!("Initial Discord RPC update failed: {e}");
                                        let _ = c.close();
                                        client = None;
                                        connected = false;
                                    }
                                }
                                Err(e) => {
                                    retries = retries.saturating_add(1);
                                    debug!("Discord RPC connect attempt {retries} failed: {e}");
                                    let backoff = if retries <= 10 { 5 } else { 15 };
                                    for _ in 0..(backoff * 2) {
                                        if stop_rx.try_recv().is_ok() {
                                            return;
                                        }
                                        std::thread::sleep(Duration::from_millis(500));
                                    }
                                    continue;
                                }
                            }
                        }
                    }

                    let mut latest_state: Option<PlayerState> = None;
                    let mut lagged = false;
                    loop {
                        match events.try_recv() {
                            Ok(PlayerEvent::StateChanged(s)) => {
                                latest_state = Some(s);
                            }
                            Ok(_) => {}
                            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                                lagged = true;
                                continue;
                            }
                            Err(broadcast::error::TryRecvError::Empty) => break,
                            Err(broadcast::error::TryRecvError::Closed) => {
                                if let Some(ref mut c) = client {
                                    let _ = c.clear_activity();
                                    let _ = c.close();
                                }
                                return;
                            }
                        }
                    }

                    if latest_state.is_none() && lagged {
                        latest_state = Some(store.blocking_get_state());
                    }

                    if let Some(state) = latest_state {
                        if let Some(ref mut c) = client {
                            if let Err(e) = sync_activity(
                                c,
                                &state,
                                &mut last_sent,
                                &mut last_cleared,
                                &mut last_rpc_at,
                            ) {
                                warn!("Discord RPC update failed: {e}");
                                let _ = c.close();
                                client = None;
                                connected = false;
                                last_sent = None;
                                last_cleared = false;
                            }
                        }
                    }

                    std::thread::sleep(Duration::from_millis(400));
                }
            })
            .ok();

        Self { stop_tx }
    }

    pub fn stop(self) {
        let _ = self.stop_tx.try_send(());
    }
}

fn sync_activity(
    client: &mut DiscordIpcClient,
    state: &PlayerState,
    last_sent: &mut Option<SentActivity>,
    last_cleared: &mut bool,
    last_rpc_at: &mut Instant,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(ref video) = state.video_details else {
        if !*last_cleared {
            client.clear_activity()?;
            *last_sent = None;
            *last_cleared = true;
            *last_rpc_at = Instant::now();
        }
        return Ok(());
    };

    // During brief buffering between tracks, avoid flickering or clearing.
    if state.track_state == VideoState::Buffering {
        return Ok(());
    }

    // Match Spotify behavior: clear Discord presence when paused or stopped.
    if state.track_state == VideoState::Paused || state.track_state == VideoState::Unknown {
        if !*last_cleared || last_sent.is_some() {
            client.clear_activity()?;
            *last_sent = None;
            *last_cleared = true;
            *last_rpc_at = Instant::now();
        }
        return Ok(());
    }

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let progress = state.video_progress.max(0.0) as i64;
    let start = now_secs - progress;
    let thumb_url = resolve_discord_thumbnail(video);

    let candidate = SentActivity {
        video_id: video.id.clone(),
        title: video.title.clone(),
        author: video.author.clone(),
        album: video.album.clone(),
        thumb_url: thumb_url.clone(),
        duration_seconds: video.duration_seconds,
        track_state: state.track_state,
        start_epoch_secs: start,
    };

    if !should_send_update(last_sent.as_ref(), &candidate) {
        return Ok(());
    }

    // Respect a small minimum gap on rapid metadata bursts unless the track itself changed
    let track_changed = last_sent
        .as_ref()
        .is_none_or(|prev| prev.video_id != candidate.video_id);
    if !track_changed && last_rpc_at.elapsed() < Duration::from_secs(2) {
        return Ok(());
    }

    update_discord_activity(client, video, start, thumb_url.as_deref())?;
    *last_sent = Some(candidate);
    *last_cleared = false;
    *last_rpc_at = Instant::now();
    Ok(())
}

fn should_send_update(previous: Option<&SentActivity>, next: &SentActivity) -> bool {
    let Some(prev) = previous else {
        return true;
    };

    if prev.video_id != next.video_id
        || prev.title != next.title
        || prev.author != next.author
        || prev.album != next.album
        || prev.thumb_url != next.thumb_url
        || prev.duration_seconds != next.duration_seconds
        || prev.track_state != next.track_state
    {
        return true;
    }

    // Only resend timestamps if the user seeked (or playback drifted >= 3s)
    (next.start_epoch_secs - prev.start_epoch_secs).abs() >= SEEK_DRIFT_THRESHOLD_SECS
}

fn update_discord_activity(
    client: &mut DiscordIpcClient,
    video: &VideoDetails,
    start: i64,
    thumb_url: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    let details = sanitize_discord_text(&video.title, "YouTube Music");
    let state_text = sanitize_discord_text(&video.author, "YouTube Music");

    let mut assets = activity::Assets::new();
    let mut has_assets = false;
    if let Some(url) = thumb_url {
        assets = assets.large_image(url);
        has_assets = true;
    }

    if let Some(ref album) = video.album {
        let trimmed = album.trim();
        if trimmed.len() >= 2 {
            let album_text = sanitize_discord_text(trimmed, "YouTube Music");
            assets = assets.large_text(&album_text);
            return send_activity(client, video, &details, &state_text, start, Some(assets));
        }
    }

    send_activity(
        client,
        video,
        &details,
        &state_text,
        start,
        has_assets.then_some(assets),
    )
}

fn send_activity(
    client: &mut DiscordIpcClient,
    video: &VideoDetails,
    details: &str,
    state_text: &str,
    start: i64,
    assets: Option<activity::Assets<'_>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let watch_url = format!("https://music.youtube.com/watch?v={}", video.id);
    let mut act = activity::Activity::new()
        .details(details)
        .state(state_text)
        .activity_type(activity::ActivityType::Listening);

    if let Some(a) = assets {
        act = act.assets(a);
    }

    if video.duration_seconds > 0 && !video.is_live {
        let end = start + video.duration_seconds as i64;
        act = act.timestamps(activity::Timestamps::new().start(start).end(end));
    } else {
        act = act.timestamps(activity::Timestamps::new().start(start));
    }

    if !video.id.is_empty() {
        act = act.buttons(vec![activity::Button::new(
            "Escuchar en YouTube Music",
            &watch_url,
        )]);
    }

    client.set_activity(act)?;
    Ok(())
}

/// Resolves a Discord-compatible cover art URL (<= 256 bytes, clean HTTPS).
/// Falls back to `https://i.ytimg.com/vi/<id>/hqdefault.jpg` whenever thumbnails
/// are missing, too long, or signed with `?sqp=...`.
fn resolve_discord_thumbnail(video: &VideoDetails) -> Option<String> {
    let ytimg_fallback = |id: &str| {
        if id.is_empty() {
            None
        } else {
            Some(format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
        }
    };

    let Some(raw) = video.best_thumbnail_url() else {
        return ytimg_fallback(&video.id);
    };

    let normalized = if raw.starts_with("//") {
        format!("https:{raw}")
    } else {
        raw.to_string()
    };

    if !normalized.starts_with("https://") && !normalized.starts_with("http://") {
        return ytimg_fallback(&video.id);
    }

    // Signed i.ytimg.com URLs (?sqp=...) can exceed 256 chars or fail Discord's image proxy.
    // Clean hqdefault.jpg is short, reliable, and exists for every YouTube video.
    if normalized.contains("ytimg.com/vi/") && normalized.contains('?') {
        return ytimg_fallback(&video.id);
    }

    if normalized.len() <= DISCORD_MAX_IMAGE_BYTES {
        Some(normalized)
    } else {
        ytimg_fallback(&video.id)
    }
}

/// Discord RPC requires text fields (`details`, `state`, `large_text`) to be 2..=128 bytes.
fn sanitize_discord_text(input: &str, fallback: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    if trimmed.len() == 1 {
        return format!("{trimmed} ");
    }
    if trimmed.len() <= DISCORD_MAX_STR_BYTES {
        return trimmed.to_string();
    }

    let max_body = DISCORD_MAX_STR_BYTES - 3; // room for "..."
    let mut end = max_body;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &trimmed[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytmd_core::{LikeStatus, Thumbnail, VideoType};

    fn sample_video(id: &str, thumbs: Vec<Thumbnail>) -> VideoDetails {
        VideoDetails {
            album: Some("Test Album".into()),
            album_id: None,
            author: "Artist".into(),
            channel_id: String::new(),
            duration_seconds: 180,
            thumbnails: thumbs,
            title: "Song Title".into(),
            id: id.into(),
            like_status: LikeStatus::Unknown,
            video_type: VideoType::MusicAudio,
            is_live: false,
        }
    }

    #[test]
    fn thumbnail_uses_lh3_when_short() {
        let url = "https://lh3.googleusercontent.com/abc123=w544-h544-l90-rj";
        let v = sample_video(
            "dQw4w9WgXcQ",
            vec![Thumbnail {
                url: url.into(),
                width: 544,
                height: 544,
            }],
        );
        assert_eq!(resolve_discord_thumbnail(&v).as_deref(), Some(url));
    }

    #[test]
    fn thumbnail_strips_signed_ytimg_to_hqdefault() {
        let v = sample_video(
            "dQw4w9WgXcQ",
            vec![Thumbnail {
                url: "https://i.ytimg.com/vi/dQw4w9WgXcQ/sddefault.jpg?sqp=-oaymwEW&rs=AMz".into(),
                width: 640,
                height: 480,
            }],
        );
        assert_eq!(
            resolve_discord_thumbnail(&v).as_deref(),
            Some("https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg")
        );
    }

    #[test]
    fn thumbnail_falls_back_to_hqdefault_when_empty_or_too_long() {
        let v_empty = sample_video("abc123XYZ00", vec![]);
        assert_eq!(
            resolve_discord_thumbnail(&v_empty).as_deref(),
            Some("https://i.ytimg.com/vi/abc123XYZ00/hqdefault.jpg")
        );

        let long_url = format!("https://lh3.googleusercontent.com/{}", "a".repeat(260));
        let v_long = sample_video(
            "abc123XYZ00",
            vec![Thumbnail {
                url: long_url,
                width: 544,
                height: 544,
            }],
        );
        assert_eq!(
            resolve_discord_thumbnail(&v_long).as_deref(),
            Some("https://i.ytimg.com/vi/abc123XYZ00/hqdefault.jpg")
        );
    }

    #[test]
    fn sanitize_handles_short_empty_and_utf8_long_strings() {
        assert_eq!(sanitize_discord_text("", "Fallback"), "Fallback");
        assert_eq!(sanitize_discord_text("X", "Fallback"), "X ");
        let long = "Canción ".repeat(30);
        let sanitized = sanitize_discord_text(&long, "Fallback");
        assert!(sanitized.len() <= DISCORD_MAX_STR_BYTES);
        assert!(sanitized.ends_with("..."));
    }

    #[test]
    fn should_send_update_ignores_normal_ticks_but_detects_track_change_and_seek() {
        let base = SentActivity {
            video_id: "id1".into(),
            title: "Song 1".into(),
            author: "Artist".into(),
            album: None,
            thumb_url: Some("https://i.ytimg.com/vi/id1/hqdefault.jpg".into()),
            duration_seconds: 200,
            track_state: VideoState::Playing,
            start_epoch_secs: 1000,
        };

        // 1s jitter during normal playback -> do NOT resend
        let tick = SentActivity {
            start_epoch_secs: 1001,
            ..base.clone()
        };
        assert!(!should_send_update(Some(&base), &tick));

        // 5s seek -> resend
        let seek = SentActivity {
            start_epoch_secs: 1005,
            ..base.clone()
        };
        assert!(should_send_update(Some(&base), &seek));

        // Track change -> resend
        let next_song = SentActivity {
            video_id: "id2".into(),
            title: "Song 2".into(),
            ..base.clone()
        };
        assert!(should_send_update(Some(&base), &next_song));
    }
}
