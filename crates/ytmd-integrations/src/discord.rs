use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use ytmd_core::{PlayerEvent, PlayerState, PlayerStateStore, VideoState};

const DISCORD_CLIENT_ID: &str = "1143202598460076053";

pub struct DiscordPresenceHandle {
    stop_tx: mpsc::Sender<()>,
}

impl DiscordPresenceHandle {
    pub fn start(store: PlayerStateStore) -> Self {
        let (stop_tx, mut stop_rx) = mpsc::channel::<()>(1);
        let mut events = store.subscribe();

        std::thread::Builder::new()
            .name("ytmd-discord-rpc".into())
            .spawn(move || {
                let mut client = match DiscordIpcClient::new(DISCORD_CLIENT_ID) {
                    Ok(c) => c,
                    Err(e) => {
                        warn!("Failed to create Discord IPC client: {e}");
                        return;
                    }
                };
                let mut connected = false;
                let mut retries = 0;

                loop {
                    if stop_rx.try_recv().is_ok() {
                        if connected {
                            let _ = client.clear_activity();
                            let _ = client.close();
                        }
                        break;
                    }

                    if !connected {
                        if retries < 30 {
                            match client.connect() {
                                Ok(_) => {
                                    connected = true;
                                    retries = 0;
                                    info!("Connected to Discord Rich Presence");
                                }
                                Err(e) => {
                                    retries += 1;
                                    debug!("Discord RPC connect attempt {retries}/30 failed: {e}");
                                    std::thread::sleep(Duration::from_secs(5));
                                    continue;
                                }
                            }
                        } else {
                            std::thread::sleep(Duration::from_secs(10));
                            continue;
                        }
                    }

                    let mut latest_state: Option<PlayerState> = None;
                    while let Ok(ev) = events.try_recv() {
                        if let PlayerEvent::StateChanged(s) = ev {
                            latest_state = Some(s);
                        }
                    }

                    if let Some(state) = latest_state {
                        if let Err(e) = update_discord_activity(&mut client, &state) {
                            warn!("Discord RPC update failed: {e}");
                            connected = false;
                        }
                    }

                    std::thread::sleep(Duration::from_millis(900));
                }
            })
            .ok();

        Self { stop_tx }
    }

    pub fn stop(self) {
        let _ = self.stop_tx.try_send(());
    }
}

fn update_discord_activity(
    client: &mut DiscordIpcClient,
    state: &PlayerState,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(ref video) = state.video_details else {
        client.clear_activity()?;
        return Ok(());
    };

    if state.track_state == VideoState::Paused || state.track_state == VideoState::Unknown {
        let act = activity::Activity::new()
            .details(&video.title)
            .state(&video.author)
            .activity_type(activity::ActivityType::Listening);
        client.set_activity(act)?;
        return Ok(());
    }

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let progress = state.video_progress as i64;
    let start = now_secs - progress;
    let end = start + video.duration_seconds as i64;

    let thumb = video.best_thumbnail_url().unwrap_or("ytmd-logo");
    let mut assets = activity::Assets::new()
        .large_image(if thumb.len() <= 256 {
            thumb
        } else {
            "ytmd-logo"
        })
        .small_image("play-border")
        .small_text("Playing");
    if let Some(ref album) = video.album {
        assets = assets.large_text(album);
    }

    let watch_url = format!("https://music.youtube.com/watch?v={}", video.id);
    let act = activity::Activity::new()
        .details(&video.title)
        .state(&video.author)
        .activity_type(activity::ActivityType::Listening)
        .timestamps(activity::Timestamps::new().start(start).end(end))
        .assets(assets)
        .buttons(vec![activity::Button::new(
            "Play on YouTube Music",
            &watch_url,
        )]);

    client.set_activity(act)?;
    Ok(())
}
