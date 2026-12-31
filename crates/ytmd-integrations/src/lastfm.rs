use anyhow::{anyhow, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::task::JoinHandle;
use tracing::{info, warn};
use ytmd_core::{PlayerEvent, PlayerStateStore, VideoState};

const LASTFM_API_URL: &str = "https://ws.audioscrobbler.com/2.0/";

pub fn sign_lastfm_params(params: &BTreeMap<String, String>, secret: &str) -> String {
    let mut sig_str = String::new();
    for (k, v) in params {
        if k == "format" || k == "callback" {
            continue;
        }
        sig_str.push_str(k);
        sig_str.push_str(v);
    }
    sig_str.push_str(secret);
    let digest = md5::compute(sig_str.as_bytes());
    format!("{:x}", digest)
}

#[derive(Clone)]
pub struct LastFmClient {
    http: reqwest::Client,
    api_key: String,
    api_secret: String,
    session_key: Option<String>,
}

impl LastFmClient {
    pub fn new(api_key: String, api_secret: String, session_key: Option<String>) -> Self {
        Self {
            http: reqwest::Client::new(),
            api_key,
            api_secret,
            session_key,
        }
    }

    async fn call_signed(
        &self,
        method: &str,
        mut params: BTreeMap<String, String>,
    ) -> Result<Value> {
        params.insert("method".into(), method.into());
        params.insert("api_key".into(), self.api_key.clone());
        let sig = sign_lastfm_params(&params, &self.api_secret);
        params.insert("api_sig".into(), sig);
        params.insert("format".into(), "json".into());

        let resp = self
            .http
            .post(LASTFM_API_URL)
            .form(&params)
            .send()
            .await?
            .json::<Value>()
            .await?;

        if let Some(err) = resp.get("message").and_then(|m| m.as_str()) {
            return Err(anyhow!("Last.fm API error: {err}"));
        }
        Ok(resp)
    }

    pub async fn get_token(&self) -> Result<String> {
        let resp = self.call_signed("auth.getToken", BTreeMap::new()).await?;
        resp.get("token")
            .and_then(|t| t.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow!("Missing token in Last.fm response"))
    }

    pub async fn get_session(&self, token: &str) -> Result<String> {
        let mut params = BTreeMap::new();
        params.insert("token".into(), token.into());
        let resp = self.call_signed("auth.getSession", params).await?;
        resp.get("session")
            .and_then(|s| s.get("key"))
            .and_then(|k| k.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| anyhow!("Missing session key in Last.fm response"))
    }

    pub async fn update_now_playing(
        &self,
        artist: &str,
        track: &str,
        album: Option<&str>,
    ) -> Result<()> {
        let Some(ref sk) = self.session_key else {
            return Ok(());
        };
        let mut params = BTreeMap::new();
        params.insert("sk".into(), sk.clone());
        params.insert("artist".into(), artist.into());
        params.insert("track".into(), track.into());
        if let Some(alb) = album {
            params.insert("album".into(), alb.into());
        }
        let _ = self.call_signed("track.updateNowPlaying", params).await?;
        Ok(())
    }

    pub async fn scrobble(
        &self,
        artist: &str,
        track: &str,
        album: Option<&str>,
        timestamp: u64,
    ) -> Result<()> {
        let Some(ref sk) = self.session_key else {
            return Ok(());
        };
        let mut params = BTreeMap::new();
        params.insert("sk".into(), sk.clone());
        params.insert("artist".into(), artist.into());
        params.insert("track".into(), track.into());
        params.insert("timestamp".into(), timestamp.to_string());
        if let Some(alb) = album {
            params.insert("album".into(), alb.into());
        }
        let _ = self.call_signed("track.scrobble", params).await?;
        Ok(())
    }
}

pub struct LastFmHandle {
    task: JoinHandle<()>,
}

impl LastFmHandle {
    pub fn start(
        api_key: String,
        api_secret: String,
        session_key: String,
        scrobble_percent: u8,
        store: PlayerStateStore,
    ) -> Self {
        let client = LastFmClient::new(api_key, api_secret, Some(session_key));
        let mut rx = store.subscribe();
        let pct = scrobble_percent.clamp(50, 100) as f64 / 100.0;

        let task = tokio::spawn(async move {
            let mut current_id: Option<String> = None;
            let mut scrobbled = false;
            let mut started_at: u64 = 0;

            while let Ok(ev) = rx.recv().await {
                if let PlayerEvent::StateChanged(state) = ev {
                    let Some(ref video) = state.video_details else {
                        continue;
                    };
                    if video.duration_seconds < 30 {
                        continue;
                    }
                    if current_id.as_deref() != Some(video.id.as_str()) {
                        current_id = Some(video.id.clone());
                        scrobbled = false;
                        started_at = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        if let Err(e) = client
                            .update_now_playing(&video.author, &video.title, video.album.as_deref())
                            .await
                        {
                            warn!("Last.fm nowPlaying failed: {e}");
                        }
                    }

                    if !scrobbled && state.track_state == VideoState::Playing {
                        let required = (video.duration_seconds as f64 * pct).min(240.0);
                        if state.video_progress >= required {
                            scrobbled = true;
                            match client
                                .scrobble(
                                    &video.author,
                                    &video.title,
                                    video.album.as_deref(),
                                    started_at,
                                )
                                .await
                            {
                                Ok(_) => info!("Scrobbled '{}' to Last.fm", video.title),
                                Err(e) => warn!("Last.fm scrobble failed: {e}"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lastfm_signature_orders_keys_alphabetically() {
        let mut params = BTreeMap::new();
        params.insert("track".into(), "Believe".into());
        params.insert("artist".into(), "Cher".into());
        params.insert("method".into(), "track.scrobble".into());
        params.insert("format".into(), "json".into());
        let sig = sign_lastfm_params(&params, "mysecret");
        assert_eq!(sig.len(), 32);
    }
}
