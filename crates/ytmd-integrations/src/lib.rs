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
use ytmd_core::{AppConfig, PendingAuthRequest, PlayerCommand, PlayerStateStore};

pub struct IntegrationManager {
    store: PlayerStateStore,
    cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
    auth_prompt_tx: mpsc::UnboundedSender<PendingAuthRequest>,
    config: Arc<RwLock<AppConfig>>,
    companion: Option<CompanionServerHandle>,
    discord: Option<DiscordPresenceHandle>,
    lastfm: Option<LastFmHandle>,
    listenbrainz: Option<ListenBrainzHandle>,
}

impl IntegrationManager {
    pub fn new(
        store: PlayerStateStore,
        cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
        auth_prompt_tx: mpsc::UnboundedSender<PendingAuthRequest>,
        config: Arc<RwLock<AppConfig>>,
    ) -> Self {
        Self {
            store,
            cmd_tx,
            auth_prompt_tx,
            config,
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
            ));
        }

        // Discord Rich Presence
        if let Some(old) = self.discord.take() {
            old.stop();
        }
        if cfg.integrations.discord_presence_enabled {
            self.discord = Some(DiscordPresenceHandle::start(self.store.clone()));
        }

        // Last.fm
        if let Some(old) = self.lastfm.take() {
            old.stop();
        }
        if cfg.integrations.lastfm_enabled {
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
        // ListenBrainz
        if let Some(old) = self.listenbrainz.take() {
            old.stop();
        }
        if cfg.listenbrainz.enabled && !cfg.listenbrainz.user_token.trim().is_empty() {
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
