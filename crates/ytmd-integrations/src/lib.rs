pub mod autostart;
pub mod awake;
pub mod companion;
pub mod discord;
pub mod hotkeys;
pub mod lastfm;
pub mod listenbrainz;
pub mod media_controls;
pub mod notifications;
pub mod taskbar;
pub mod tray;
pub mod vault;

use companion::CompanionServerHandle;
use discord::DiscordPresenceHandle;
use lastfm::LastFmHandle;
use listenbrainz::ListenBrainzHandle;
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use ytmd_core::{
    AppConfig, ConfigPersistence, PendingAuthRequest, PlayerCommandSender, PlayerStateStore,
};

pub struct IntegrationManager {
    store: PlayerStateStore,
    cmd_tx: PlayerCommandSender,
    auth_prompt_tx: mpsc::Sender<PendingAuthRequest>,
    config: Arc<RwLock<AppConfig>>,
    persistence: Option<Arc<dyn ConfigPersistence>>,
    companion: Option<CompanionServerHandle>,
    discord: Option<DiscordPresenceHandle>,
    lastfm: Option<LastFmHandle>,
    listenbrainz: Option<ListenBrainzHandle>,
}

impl IntegrationManager {
    pub fn new(
        store: PlayerStateStore,
        cmd_tx: PlayerCommandSender,
        auth_prompt_tx: mpsc::Sender<PendingAuthRequest>,
        config: Arc<RwLock<AppConfig>>,
        persistence: Option<Arc<dyn ConfigPersistence>>,
    ) -> Self {
        Self {
            store,
            cmd_tx,
            auth_prompt_tx,
            config,
            persistence,
            companion: None,
            discord: None,
            lastfm: None,
            listenbrainz: None,
        }
    }

    pub async fn sync_with_config(&mut self) {
        let cfg = self.config.read().await.clone();

        // Companion Server
        if let Some(old) = self.companion.take() {
            old.stop();
        }
        if cfg.integrations.companion_server_enabled {
            self.companion = Some(CompanionServerHandle::start(
                cfg.integrations.companion_server_port,
                cfg.integrations.companion_server_allow_lan,
                cfg.integrations.companion_server_cors_wildcard,
                self.store.clone(),
                self.cmd_tx.clone(),
                self.auth_prompt_tx.clone(),
                self.config.clone(),
                self.persistence.clone(),
            ));
        }

        // Discord Rich Presence (suppressed during private listening)
        if let Some(old) = self.discord.take() {
            old.stop();
        }
        if !cfg.private_listening && cfg.integrations.discord_presence_enabled {
            self.discord = Some(DiscordPresenceHandle::start(self.store.clone()));
        }

        // Last.fm (suppressed during private listening)
        if let Some(old) = self.lastfm.take() {
            old.stop();
        }
        if !cfg.private_listening && cfg.integrations.lastfm_enabled {
            if let Some(ref session_key) = cfg.lastfm.session_key {
                if !cfg.lastfm.api_key.trim().is_empty()
                    && !cfg.lastfm.api_secret.trim().is_empty()
                    && !session_key.trim().is_empty()
                {
                    self.lastfm = Some(LastFmHandle::start(
                        cfg.lastfm.api_key,
                        cfg.lastfm.api_secret,
                        session_key.clone(),
                        cfg.lastfm.scrobble_percent,
                        self.store.clone(),
                    ));
                }
            }
        }
        // ListenBrainz (suppressed during private listening)
        if let Some(old) = self.listenbrainz.take() {
            old.stop();
        }
        if !cfg.private_listening
            && cfg.listenbrainz.enabled
            && !cfg.listenbrainz.user_token.trim().is_empty()
        {
            self.listenbrainz = Some(ListenBrainzHandle::start(
                cfg.listenbrainz.server_url,
                cfg.listenbrainz.user_token,
                self.store.clone(),
            ));
        }
    }

    pub fn shutdown(mut self) {
        if let Some(c) = self.companion.take() {
            c.stop();
        }
        if let Some(d) = self.discord.take() {
            d.stop();
        }
        if let Some(l) = self.lastfm.take() {
            l.stop();
        }
        if let Some(lb) = self.listenbrainz.take() {
            lb.stop();
        }
    }
}

pub fn validate_http_url(url: &str) -> std::io::Result<String> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed
            .chars()
            .any(|c| c.is_control() || c == '"' || c == ' ')
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Invalid URL characters",
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("https://") && !lower.starts_with("http://") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Only http:// and https:// URLs are allowed",
        ));
    }
    Ok(trimmed.to_string())
}

pub fn open_http_url(url: &str) -> std::io::Result<()> {
    let validated = validate_http_url(url)?;
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::{w, PCWSTR};
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let wide: Vec<u16> = OsStr::new(&validated)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let res = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide.as_ptr()),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };
        if (res.0 as usize) <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecuteW failed with code {}",
                res.0 as usize
            )));
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(&validated).spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&validated)
            .spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod url_tests {
    use super::*;

    #[test]
    fn validate_http_url_rejects_shell_and_non_http_schemes() {
        assert!(validate_http_url("https://music.youtube.com/watch?v=123").is_ok());
        assert!(validate_http_url("http://127.0.0.1:9863").is_ok());
        assert!(validate_http_url("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("https://example.com/\" & calc.exe").is_err());
        assert!(validate_http_url("https://example.com/\ncalc").is_err());
    }

    #[test]
    fn private_listening_suppresses_external_integrations() {
        let mut cfg = AppConfig {
            private_listening: true,
            ..Default::default()
        };
        cfg.integrations.discord_presence_enabled = true;
        cfg.integrations.lastfm_enabled = true;
        cfg.listenbrainz.enabled = true;
        cfg.listenbrainz.user_token = "lb-tok".to_string();

        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(8, 4);
        let (auth_tx, _auth_rx) = tokio::sync::mpsc::channel(4);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut mgr =
            IntegrationManager::new(store, cmd_tx, auth_tx, Arc::new(RwLock::new(cfg)), None);
        rt.block_on(mgr.sync_with_config());
        assert!(mgr.discord.is_none());
        assert!(mgr.lastfm.is_none());
        assert!(mgr.listenbrainz.is_none());
        mgr.shutdown();
    }
}
