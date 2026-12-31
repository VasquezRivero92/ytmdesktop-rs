use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use ytmd_core::{AppConfig, PlayerEvent, PlayerStateStore, VideoState};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QueuedListen {
    listened_at: u64,
    artist_name: String,
    track_name: String,
    release_name: Option<String>,
}

fn queue_path() -> PathBuf {
    AppConfig::data_dir().join("listenbrainz_queue.json")
}

fn load_queue() -> Vec<QueuedListen> {
    std::fs::read_to_string(queue_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_queue(items: &[QueuedListen]) {
    let path = queue_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, raw);
    }
}

pub struct ListenBrainzHandle {
    task: JoinHandle<()>,
}

impl ListenBrainzHandle {
    pub fn start(server_url: String, user_token: String, store: PlayerStateStore) -> Self {
        let base = server_url.trim_end_matches('/').to_string();
        let task = tokio::spawn(async move {
            let client = Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default();

            // Flush any previously queued offline scrobbles
            flush_offline_queue(&client, &base, &user_token).await;

            let mut rx = store.subscribe();
            let mut current_id = String::new();
            let mut scrobbled = false;

            while let Ok(ev) = rx.recv().await {
                if let PlayerEvent::StateChanged(st) = ev {
                    let Some(ref details) = st.video_details else {
                        continue;
                    };
                    if details.id != current_id {
                        current_id = details.id.clone();
                        scrobbled = false;
                        let _ = submit_playing_now(
                            &client,
                            &base,
                            &user_token,
                            &details.author,
                            &details.title,
                            details.album.as_deref(),
                        )
                        .await;
                    }

                    if !scrobbled && st.track_state == VideoState::Playing {
                        let threshold =
                            (details.duration_seconds as f64 * 0.5).min(240.0).max(30.0);
                        if st.video_progress >= threshold {
                            scrobbled = true;
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            let listen = QueuedListen {
                                listened_at: now,
                                artist_name: details.author.clone(),
                                track_name: details.title.clone(),
                                release_name: details.album.clone(),
                            };
                            if let Err(e) =
                                submit_single(&client, &base, &user_token, &listen).await
                            {
                                warn!("ListenBrainz submit failed (queued offline): {e}");
                                let mut q = load_queue();
                                q.push(listen);
                                save_queue(&q);
                            } else {
                                debug!(
                                    "ListenBrainz scrobbled: {} - {}",
                                    details.author, details.title
                                );
                                flush_offline_queue(&client, &base, &user_token).await;
                            }
                        }
                    }
                }
            }
        });
        Self { task }
    }

    pub fn stop(self) {
        self.task.abort();
    }
}

async fn submit_playing_now(
    client: &Client,
    base: &str,
    token: &str,
    artist: &str,
    track: &str,
    album: Option<&str>,
) -> anyhow::Result<()> {
    let mut meta = json!({
        "artist_name": artist,
        "track_name": track,
    });
    if let Some(alb) = album.filter(|a| !a.trim().is_empty()) {
        meta["release_name"] = json!(alb);
    }
    let body = json!({
        "listen_type": "playing_now",
        "payload": [{ "track_metadata": meta }]
    });
    let resp = client
        .post(format!("{base}/1/submit-listens"))
        .header("Authorization", format!("Token {token}"))
        .json(&body)
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status());
    }
    Ok(())
}

async fn submit_single(
    client: &Client,
    base: &str,
    token: &str,
    listen: &QueuedListen,
) -> anyhow::Result<()> {
    let mut meta = json!({
        "artist_name": listen.artist_name,
        "track_name": listen.track_name,
    });
    if let Some(ref alb) = listen.release_name {
        if !alb.trim().is_empty() {
            meta["release_name"] = json!(alb);
        }
    }
    let body = json!({
        "listen_type": "single",
        "payload": [{
            "listened_at": listen.listened_at,
            "track_metadata": meta
        }]
    });
    let resp = client
        .post(format!("{base}/1/submit-listens"))
        .header("Authorization", format!("Token {token}"))
        .json(&body)
        .send()
        .await?;
    if !resp.status().is_success() {
        anyhow::bail!("HTTP {}", resp.status());
    }
    Ok(())
}

async fn flush_offline_queue(client: &Client, base: &str, token: &str) {
    let queue = load_queue();
    if queue.is_empty() {
        return;
    }
    let mut remaining = Vec::new();
    for item in queue {
        if submit_single(client, base, token, &item).await.is_err() {
            remaining.push(item);
        }
    }
    save_queue(&remaining);
}
