use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::warn;
use ytmd_core::{PlayerCommand, PlayerState, VideoState};

pub struct OsMediaControls {
    controls: MediaControls,
    last_track_key: Option<(String, String, String)>,
    last_playback_state: Option<VideoState>,
    last_playback_secs: u64,
}

impl OsMediaControls {
    pub fn new(
        hwnd: Option<isize>,
        cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
    ) -> anyhow::Result<Self> {
        let hwnd_ptr = hwnd.map(|h| h as *mut std::ffi::c_void);
        let config = PlatformConfig {
            dbus_name: "ytmdesktop_rs",
            display_name: "YouTube Music Desktop",
            hwnd: hwnd_ptr,
        };
        let mut controls = MediaControls::new(config)
            .map_err(|e| anyhow::anyhow!("Failed to create OS MediaControls: {e:?}"))?;

        controls
            .attach(move |event: MediaControlEvent| {
                let cmd = match event {
                    MediaControlEvent::Play => Some(PlayerCommand::Play),
                    MediaControlEvent::Pause => Some(PlayerCommand::Pause),
                    MediaControlEvent::Toggle => Some(PlayerCommand::PlayPause),
                    MediaControlEvent::Next => Some(PlayerCommand::Next),
                    MediaControlEvent::Previous => Some(PlayerCommand::Previous),
                    MediaControlEvent::Stop => Some(PlayerCommand::Stop),
                    MediaControlEvent::SetPosition(pos) => {
                        Some(PlayerCommand::SeekTo(pos.0.as_secs_f64()))
                    }
                    _ => None,
                };
                if let Some(c) = cmd {
                    let _ = cmd_tx.send(c);
                }
            })
            .map_err(|e| anyhow::anyhow!("Failed to attach MediaControls handler: {e:?}"))?;

        Ok(Self {
            controls,
            last_track_key: None,
            last_playback_state: None,
            last_playback_secs: 0,
        })
    }

    pub fn update(&mut self, state: &PlayerState) {
        if let Some(ref video) = state.video_details {
            let track_key = (video.id.clone(), video.title.clone(), video.author.clone());
            if self.last_track_key.as_ref() != Some(&track_key) {
                self.last_track_key = Some(track_key);
                let duration = if video.duration_seconds > 0 {
                    Some(Duration::from_secs(video.duration_seconds))
                } else {
                    None
                };
                if let Err(e) = self.controls.set_metadata(MediaMetadata {
                    title: Some(&video.title),
                    artist: Some(&video.author),
                    album: video.album.as_deref(),
                    cover_url: video.best_thumbnail_url(),
                    duration,
                }) {
                    warn!("MediaControls set_metadata failed: {e:?}");
                }
            }
        }

        let current_secs = state.video_progress.max(0.0) as u64;
        let state_changed = self.last_playback_state != Some(state.track_state);
        let jumped = current_secs.abs_diff(self.last_playback_secs) >= 2;
        if state_changed || jumped {
            self.last_playback_state = Some(state.track_state);
            self.last_playback_secs = current_secs;

            let pos = Some(MediaPosition(Duration::from_secs(current_secs)));
            let playback = match state.track_state {
                VideoState::Playing => MediaPlayback::Playing { progress: pos },
                VideoState::Paused | VideoState::Buffering => {
                    MediaPlayback::Paused { progress: pos }
                }
                VideoState::Unknown => MediaPlayback::Stopped,
            };
            if let Err(e) = self.controls.set_playback(playback) {
                warn!("MediaControls set_playback failed: {e:?}");
            }
        }
    }
}
