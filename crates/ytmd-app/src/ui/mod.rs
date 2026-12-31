pub mod auth_modal;
mod chrome;
mod compact;
mod discover;
pub mod icons;
mod listening;
pub mod miniplayer;
mod palette;
mod performance;
pub mod player_bar;
pub mod settings;
pub mod sidebar;
mod stats;
pub mod studio_views;
pub mod theme;
pub mod views;
pub mod watch_overlay;

use crate::image_cache::ImageCache;
use crate::video_player::VideoPlayer;
use auth_modal::render_auth_modal;
use discover::render_shelves;
use egui::{
    CentralPanel, Color32, CornerRadius, RichText, SidePanel, Stroke, TopBottomPanel, Vec2,
};
use miniplayer::render_miniplayer;
use player_bar::render_player_bar;
use settings::{render_settings, SettingsTab, SettingsUiState};
use sidebar::{render_sidebar, NavPage, SidebarAction};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};
use tracing::warn;
use views::{
    render_browse, render_history, render_library, render_liked_songs, render_queue, render_search,
    ViewsState,
};
use ytmd_audio::AudioEngine;
use ytmd_core::{
    strings as i18n_strings, AbRepeat, AccountInfo, AlbumOrPlaylistDetail, AppConfig,
    DownloadedTrack, LibraryData, OAuthTokens, PendingAuthRequest, PlayerCommand, PlayerEvent,
    PlayerState, SearchResultItem, ShelfSection, SponsorSegment, SyncedLyrics,
};
use ytmd_integrations::hotkeys::{HotkeyAction, HotkeyManager};
use ytmd_integrations::lastfm::LastFmClient;
use ytmd_integrations::media_controls::OsMediaControls;
use ytmd_integrations::notifications::show_song_notification;
use ytmd_integrations::taskbar::TaskbarControls;
use ytmd_integrations::tray::{AppTray, TrayAction};

type OAuthLoginRx =
    Option<oneshot::Receiver<Result<(AccountInfo, LibraryData, OAuthTokens), String>>>;

pub struct YtmdApp {
    rt: tokio::runtime::Handle,
    cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
    config: Arc<RwLock<AppConfig>>,
    local_config: AppConfig,
    events_rx: broadcast::Receiver<PlayerEvent>,
    auth_prompt_rx: mpsc::UnboundedReceiver<PendingAuthRequest>,
    pending_auth: Option<PendingAuthRequest>,

    player_state: PlayerState,
    nav: NavPage,
    nav_history: Vec<NavPage>,
    views: ViewsState,
    settings_ui: SettingsUiState,
    images: ImageCache,
    app_logo: Option<egui::TextureHandle>,
    miniplayer_open: bool,
    miniplayer_show_queue: bool,
    saved_normal_size: Option<egui::Vec2>,
    pending_miniplayer_resize: Option<egui::Vec2>,
    pending_miniplayer_reposition: bool,
    pending_miniplayer_resize_attempts: u8,
    pending_clamp_to_work_area: u8,
    watch_overlay_open: bool,
    video_player: VideoPlayer,
    video_stream_rx: Option<oneshot::Receiver<Result<(String, String), String>>>,
    video_requested_id: Option<String>,
    hwnd: Option<isize>,
    window_visible: Arc<AtomicBool>,

    // Async UI request receivers
    home_rx: Option<oneshot::Receiver<Result<Vec<ShelfSection>, String>>>,
    explore_rx: Option<oneshot::Receiver<Result<Vec<ShelfSection>, String>>>,
    library_rx: Option<oneshot::Receiver<Result<LibraryData, String>>>,
    account_rx: Option<oneshot::Receiver<Result<Option<AccountInfo>, String>>>,
    verify_import_rx: Option<oneshot::Receiver<Result<(AccountInfo, LibraryData), String>>>,
    browser_login_rx: Option<oneshot::Receiver<Result<(AccountInfo, LibraryData), String>>>,
    oauth_login_rx: OAuthLoginRx,
    search_rx: Option<oneshot::Receiver<Result<Vec<SearchResultItem>, String>>>,
    browse_rx: Option<oneshot::Receiver<Result<AlbumOrPlaylistDetail, String>>>,
    lastfm_token_rx: Option<oneshot::Receiver<Result<String, String>>>,
    lastfm_session_rx: Option<oneshot::Receiver<Result<String, String>>>,

    // Native OS integrations on main/UI thread
    media_controls: Option<OsMediaControls>,
    taskbar: Option<TaskbarControls>,
    hotkeys: Option<HotkeyManager>,
    tray: Option<AppTray>,
    last_notified_video_id: Option<String>,
    last_window_title: String,
    profile_menu_open: bool,

    // Studio & Pro audio UI state
    audio: AudioEngine,
    synced_lyrics: Option<SyncedLyrics>,
    sponsor_segments: Vec<SponsorSegment>,
    ab_repeat: AbRepeat,
    sleep_remaining_secs: Option<u64>,
    downloads: Vec<DownloadedTrack>,
    local_history: Vec<ytmd_core::PlayerQueueItem>,
    local_liked: Vec<ytmd_core::PlayerQueueItem>,
    last_like_snapshot: Option<(String, ytmd_core::LikeStatus)>,
    output_devices: Vec<String>,
    toast_message: Option<(String, Instant)>,
    last_applied_palette: Option<theme::ThemePalette>,
    extras: listening::Extras,
    performance: performance::Metrics,
    fullscreen: bool,
    command_palette_open: bool,
    command_palette_query: String,
}

impl YtmdApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ctx: &egui::Context,
        rt: tokio::runtime::Handle,
        cmd_tx: mpsc::UnboundedSender<PlayerCommand>,
        config: Arc<RwLock<AppConfig>>,
        initial_config: AppConfig,
        events_rx: broadcast::Receiver<PlayerEvent>,
        auth_prompt_rx: mpsc::UnboundedReceiver<PendingAuthRequest>,
        audio: AudioEngine,
        hwnd: Option<isize>,
    ) -> Self {
        theme::apply_ytm_theme(ctx);

        let media_controls =
            if !cfg!(test) && initial_config.integrations.enhanced_media_service_enabled {
                match OsMediaControls::new(hwnd, cmd_tx.clone()) {
                    Ok(mc) => Some(mc),
                    Err(e) => {
                        warn!("OS MediaControls unavailable: {e}");
                        None
                    }
                }
            } else {
                None
            };

        let hotkeys = if cfg!(test) {
            None
        } else {
            match HotkeyManager::new(&initial_config.shortcuts) {
                Ok(hm) => Some(hm),
                Err(e) => {
                    warn!("Global hotkeys unavailable: {e}");
                    None
                }
            }
        };

        let window_visible = Arc::new(AtomicBool::new(!initial_config.general.start_minimized));
        let wake_ctx = ctx.clone();
        let wake_ui: Arc<dyn Fn() + Send + Sync> = Arc::new(move || wake_ctx.request_repaint());

        let tray = if cfg!(test) {
            None
        } else {
            match AppTray::new(
                include_bytes!("../../../../assets/icons/ytmd.png"),
                hwnd,
                window_visible.clone(),
                cmd_tx.clone(),
                wake_ui.clone(),
            ) {
                Ok(t) => Some(t),
                Err(e) => {
                    warn!("System tray unavailable: {e}");
                    None
                }
            }
        };

        let taskbar = if cfg!(test) {
            None
        } else {
            match TaskbarControls::new(hwnd, cmd_tx.clone(), wake_ui) {
                Ok(tb) => Some(tb),
                Err(e) => {
                    warn!("Taskbar thumbnail controls unavailable: {e}");
                    None
                }
            }
        };

        let settings_ui = SettingsUiState {
            cookie_draft: initial_config
                .auth
                .youtube_cookie
                .clone()
                .unwrap_or_default(),
            account_info: if initial_config.auth.is_signed_in() {
                load_cached_account_info()
            } else {
                None
            },
            ..Default::default()
        };

        let app_logo = image::load_from_memory(include_bytes!("../../../../assets/icons/ytmd.png"))
            .ok()
            .map(|img| {
                let thumb = img.thumbnail(64, 64).to_rgba8();
                let size = [thumb.width() as usize, thumb.height() as usize];
                let color_img = egui::ColorImage::from_rgba_unmultiplied(size, thumb.as_raw());
                ctx.load_texture("ytmd_app_logo", color_img, egui::TextureOptions::LINEAR)
            });

        let image_proxy_url = initial_config.network.proxy_url.clone();
        let mut app = Self {
            rt: rt.clone(),
            cmd_tx,
            config,
            local_config: initial_config,
            events_rx,
            auth_prompt_rx,
            pending_auth: None,
            player_state: PlayerState::default(),
            nav: NavPage::Home,
            nav_history: Vec::new(),
            views: ViewsState::default(),
            settings_ui,
            images: ImageCache::new(rt, image_proxy_url.as_deref()),
            app_logo,
            miniplayer_open: false,
            miniplayer_show_queue: false,
            saved_normal_size: None,
            pending_miniplayer_resize: None,
            pending_miniplayer_reposition: false,
            pending_miniplayer_resize_attempts: 0,
            pending_clamp_to_work_area: 0,
            watch_overlay_open: false,
            video_player: VideoPlayer::new(),
            video_stream_rx: None,
            video_requested_id: None,
            hwnd,
            window_visible,
            home_rx: None,
            explore_rx: None,
            library_rx: None,
            account_rx: None,
            verify_import_rx: None,
            browser_login_rx: None,
            oauth_login_rx: None,
            search_rx: None,
            browse_rx: None,
            lastfm_token_rx: None,
            lastfm_session_rx: None,
            media_controls,
            taskbar,
            hotkeys,
            tray,
            last_notified_video_id: None,
            last_window_title: "YTM Studio".to_string(),
            profile_menu_open: false,
            audio,
            synced_lyrics: None,
            sponsor_segments: Vec::new(),
            ab_repeat: AbRepeat::default(),
            sleep_remaining_secs: None,
            downloads: Vec::new(),
            local_history: if cfg!(test) {
                vec![]
            } else {
                load_local_history()
            },
            local_liked: if cfg!(test) {
                vec![]
            } else {
                load_local_liked()
            },
            last_like_snapshot: None,
            output_devices: if cfg!(test) {
                vec![]
            } else {
                ytmd_audio::list_output_devices()
            },
            toast_message: None,
            last_applied_palette: None,
            fullscreen: false,
            extras: Default::default(),
            performance: Default::default(),
            command_palette_open: false,
            command_palette_query: String::new(),
        };

        if cfg!(test) {
            return app;
        }
        let _ = app.cmd_tx.send(PlayerCommand::LoadDownloads);
        app.request_home();
        if app.local_config.auth.is_signed_in() {
            app.request_account_info();
        }
        app
    }

    fn request_browser_login(&mut self) {
        if self.settings_ui.account_importing {
            return;
        }
        self.settings_ui.account_importing = true;
        self.settings_ui.account_status =
            "Abriendo navegador para iniciar sesión en YouTube Music...".into();
        let (tx, rx) = oneshot::channel();
        self.browser_login_rx = Some(rx);
        let _ = self
            .cmd_tx
            .send(PlayerCommand::StartBrowserLogin { respond_to: tx });
    }

    fn request_oauth_web_login(&mut self) {
        if self.settings_ui.account_importing {
            return;
        }
        self.settings_ui.account_importing = true;
        self.settings_ui.account_status =
            "Abriendo navegador para iniciar sesión con Google...".into();
        let (tx, rx) = oneshot::channel();
        self.oauth_login_rx = Some(rx);
        let _ = self.cmd_tx.send(PlayerCommand::StartOAuthWebLogin {
            client_id: self.local_config.auth.oauth_client_id.clone(),
            client_secret: self.local_config.auth.oauth_client_secret.clone(),
            respond_to: tx,
        });
    }

    fn request_account_info(&mut self) {
        let (tx, rx) = oneshot::channel();
        self.account_rx = Some(rx);
        let _ = self
            .cmd_tx
            .send(PlayerCommand::LoadAccountInfo { respond_to: tx });
    }

    fn request_verify_and_import(&mut self, cookie: String) {
        if self.settings_ui.account_importing {
            return;
        }
        self.settings_ui.account_importing = true;
        self.settings_ui.account_status = "Verificando sesión e importando biblioteca...".into();
        let (tx, rx) = oneshot::channel();
        self.verify_import_rx = Some(rx);
        let _ = self.cmd_tx.send(PlayerCommand::VerifyAndImportAccount {
            cookie,
            respond_to: tx,
        });
    }

    fn request_home(&mut self) {
        if self.views.home_loading {
            return;
        }
        self.views.home_loading = true;
        let (tx, rx) = oneshot::channel();
        self.home_rx = Some(rx);
        let _ = self.cmd_tx.send(PlayerCommand::LoadHome { respond_to: tx });
    }

    fn request_explore(&mut self) {
        if self.views.explore_loading {
            return;
        }
        self.views.explore_loading = true;
        let (tx, rx) = oneshot::channel();
        self.explore_rx = Some(rx);
        let _ = self
            .cmd_tx
            .send(PlayerCommand::LoadExplore { respond_to: tx });
    }

    fn request_library(&mut self) {
        if self.views.library_loading {
            return;
        }
        self.views.library_loading = true;
        let (tx, rx) = oneshot::channel();
        self.library_rx = Some(rx);
        let _ = self
            .cmd_tx
            .send(PlayerCommand::LoadLibraryFull { respond_to: tx });
    }

    fn request_search(&mut self) {
        let q = self.views.search_query.trim().to_string();
        if q.is_empty() {
            return;
        }
        self.views.search_loading = true;
        let (tx, rx) = oneshot::channel();
        self.search_rx = Some(rx);
        let _ = self.cmd_tx.send(PlayerCommand::Search {
            query: q,
            filter: self.views.search_filter,
            respond_to: tx,
        });
    }

    fn request_browse(&mut self, browse_id: String) {
        self.views.browse_loading = true;
        let (tx, rx) = oneshot::channel();
        self.browse_rx = Some(rx);
        let _ = self.cmd_tx.send(PlayerCommand::LoadBrowse {
            browse_id,
            respond_to: tx,
        });
    }

    fn poll_async_responses(&mut self) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                PlayerEvent::StateChanged(st) => {
                    if let Some(ref v) = st.video_details {
                        let cur_snap = (v.id.clone(), v.like_status);
                        if self.last_like_snapshot.as_ref() != Some(&cur_snap) {
                            let prev_same_track = self
                                .last_like_snapshot
                                .as_ref()
                                .is_some_and(|(id, _)| id == &v.id);
                            if v.like_status == ytmd_core::LikeStatus::Like {
                                self.record_local_like(v, true);
                            } else if prev_same_track
                                && self
                                    .last_like_snapshot
                                    .as_ref()
                                    .is_some_and(|(_, ls)| *ls == ytmd_core::LikeStatus::Like)
                            {
                                self.record_local_like(v, false);
                            }
                            self.last_like_snapshot = Some(cur_snap);
                        }
                    }
                    self.player_state = st;
                    if let Some(ref mut mc) = self.media_controls {
                        mc.update(&self.player_state);
                    }
                }
                PlayerEvent::NewPlayback(video) => {
                    if !self.local_config.private_listening {
                        self.record_local_history(&video);
                    }
                    self.extras.wave.fill(0.);
                    self.extras.changed = Some(Instant::now());
                    if self.local_config.general.show_notification_on_song_change
                        && self.last_notified_video_id.as_deref() != Some(video.id.as_str())
                    {
                        self.last_notified_video_id = Some(video.id.clone());
                        show_song_notification(&video.title, &video.author);
                    }
                }
                PlayerEvent::LyricsAvailable(lyrics) => {
                    self.views.lyrics = lyrics;
                }
                PlayerEvent::SyncedLyricsAvailable(sl) => {
                    self.synced_lyrics = sl;
                }
                PlayerEvent::SponsorSegmentsLoaded(segs) => {
                    self.sponsor_segments = segs;
                }
                PlayerEvent::SleepTimerRemaining(rem) => {
                    self.sleep_remaining_secs = rem;
                }
                PlayerEvent::DownloadsUpdated(list) => {
                    self.downloads = list;
                }
                PlayerEvent::Toast(msg) => {
                    self.toast_message = Some((msg, Instant::now()));
                }
                PlayerEvent::Error(err) => {
                    self.views.status_error = Some(err);
                }
                _ => {}
            }
        }

        if self.pending_auth.is_none() {
            if let Ok(req) = self.auth_prompt_rx.try_recv() {
                self.pending_auth = Some(req);
            }
        }

        if let Some(mut rx) = self.home_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.views.home_loading = false;
                    self.views.home_loaded = true;
                    match res {
                        Ok(s) => self.views.home_shelves = s,
                        Err(e) => self.views.status_error = Some(e),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.home_rx = Some(rx),
                Err(_) => self.views.home_loading = false,
            }
        }

        if let Some(mut rx) = self.explore_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.views.explore_loading = false;
                    self.views.explore_loaded = true;
                    match res {
                        Ok(s) => self.views.explore_shelves = s,
                        Err(e) => self.views.status_error = Some(e),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.explore_rx = Some(rx),
                Err(_) => self.views.explore_loading = false,
            }
        }

        if let Some(mut rx) = self.library_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.views.library_loading = false;
                    self.views.library_loaded = true;
                    match res {
                        Ok(data) => self.views.library_data = data,
                        Err(e) => self.views.status_error = Some(e),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.library_rx = Some(rx),
                Err(_) => self.views.library_loading = false,
            }
        }

        if let Some(mut rx) = self.browser_login_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.settings_ui.account_importing = false;
                    match res {
                        Ok((acc, lib)) => {
                            let pl_count: usize = lib.playlists.iter().map(|s| s.items.len()).sum();
                            let liked_count = lib.liked_songs.len();
                            let hist_count = lib.history.len();
                            let synced_cookie = self
                                .config
                                .try_read()
                                .ok()
                                .and_then(|c| c.auth.youtube_cookie.clone())
                                .or_else(|| {
                                    let mut reloaded = AppConfig::load().ok()?;
                                    ytmd_integrations::vault::hydrate_config_secrets(&mut reloaded);
                                    reloaded.auth.youtube_cookie
                                });
                            if let Some(c) = synced_cookie {
                                self.local_config.auth.youtube_cookie = Some(c.clone());
                                self.settings_ui.cookie_draft = c;
                            }
                            save_cached_account_info(&acc);
                            self.settings_ui.account_info = Some(acc.clone());
                            self.settings_ui.imported_summary = Some(format!(
                                "Importado: {pl_count} playlists/álbumes • {liked_count} Me gusta • {hist_count} en historial"
                            ));
                            self.settings_ui.account_status =
                                format!("Sesión iniciada como {}. Biblioteca importada.", acc.name);
                            self.views.library_data = lib;
                            self.views.library_loaded = true;
                            self.views.home_loaded = false;
                            self.request_home();
                        }
                        Err(e) => {
                            self.settings_ui.account_status = format!("Error: {e}");
                        }
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.browser_login_rx = Some(rx),
                Err(_) => self.settings_ui.account_importing = false,
            }
        }

        if let Some(mut rx) = self.oauth_login_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.settings_ui.account_importing = false;
                    match res {
                        Ok((acc, lib, tokens)) => {
                            let pl_count: usize = lib.playlists.iter().map(|s| s.items.len()).sum();
                            let liked_count = lib.liked_songs.len();
                            self.local_config.auth.oauth_access_token = Some(tokens.access_token);
                            self.local_config.auth.oauth_refresh_token = tokens.refresh_token;
                            self.local_config.auth.oauth_expires_at = Some(tokens.expires_at);
                            self.persist_config();

                            save_cached_account_info(&acc);
                            self.settings_ui.account_info = Some(acc.clone());
                            self.settings_ui.imported_summary = Some(format!(
                                "Importado: {pl_count} playlists • {liked_count} Me gusta"
                            ));
                            self.settings_ui.account_status = format!(
                                "Sesión OAuth iniciada como {}. Biblioteca importada.",
                                acc.name
                            );
                            self.views.library_data = lib;
                            self.views.library_loaded = true;
                        }
                        Err(e) => {
                            self.settings_ui.account_status = format!("Error OAuth: {e}");
                        }
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.oauth_login_rx = Some(rx),
                Err(_) => self.settings_ui.account_importing = false,
            }
        }
        if let Some(mut rx) = self.account_rx.take() {
            match rx.try_recv() {
                Ok(Ok(acc)) => {
                    if let Some(ref a) = acc {
                        save_cached_account_info(a);
                    }
                    if acc.is_some() {
                        self.settings_ui.account_info = acc;
                    }
                }
                Ok(Err(e)) => {
                    warn!("Failed to load account info: {e}");
                }
                Err(oneshot::error::TryRecvError::Empty) => self.account_rx = Some(rx),
                Err(_) => {}
            }
        }

        if let Some(mut rx) = self.verify_import_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.settings_ui.account_importing = false;
                    match res {
                        Ok((acc, lib)) => {
                            let pl_count: usize = lib.playlists.iter().map(|s| s.items.len()).sum();
                            let liked_count = lib.liked_songs.len();
                            let hist_count = lib.history.len();
                            if let Some(normalized) = ytmd_innertube::auth::normalize_cookie_input(
                                &self.settings_ui.cookie_draft,
                            ) {
                                self.local_config.auth.youtube_cookie = Some(normalized.clone());
                                self.settings_ui.cookie_draft = normalized;
                                self.persist_config();
                            }
                            save_cached_account_info(&acc);
                            self.settings_ui.account_info = Some(acc.clone());
                            self.settings_ui.imported_summary = Some(format!(
                                "Importado: {pl_count} playlists/álbumes • {liked_count} Me gusta • {hist_count} en historial"
                            ));
                            self.settings_ui.account_status =
                                format!("Sesión iniciada como {}. Biblioteca importada.", acc.name);
                            self.views.library_data = lib;
                            self.views.library_loaded = true;
                            self.views.home_loaded = false;
                            self.request_home();
                        }
                        Err(e) => {
                            self.settings_ui.account_status = format!("Error: {e}");
                        }
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.verify_import_rx = Some(rx),
                Err(_) => self.settings_ui.account_importing = false,
            }
        }

        if let Some(mut rx) = self.search_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.views.search_loading = false;
                    match res {
                        Ok(items) => self.views.search_results = items,
                        Err(e) => self.views.status_error = Some(e),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.search_rx = Some(rx),
                Err(_) => self.views.search_loading = false,
            }
        }

        if let Some(mut rx) = self.browse_rx.take() {
            match rx.try_recv() {
                Ok(res) => {
                    self.views.browse_loading = false;
                    match res {
                        Ok(detail) => self.views.browse_detail = Some(detail),
                        Err(e) => self.views.status_error = Some(e),
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) => self.browse_rx = Some(rx),
                Err(_) => self.views.browse_loading = false,
            }
        }

        if let Some(mut rx) = self.lastfm_token_rx.take() {
            match rx.try_recv() {
                Ok(Ok(token)) => {
                    let auth_url = format!(
                        "https://www.last.fm/api/auth/?api_key={}&token={}",
                        self.local_config.lastfm.api_key, token
                    );
                    self.settings_ui.lastfm_token_pending = Some(token);
                    self.settings_ui.lastfm_status =
                        "Se abrió Last.fm en tu navegador. Aprueba el acceso y pulsa '2. Completar sesión Last.fm'.".into();
                    let _ = open_url_in_browser(&auth_url);
                }
                Ok(Err(e)) => {
                    self.settings_ui.lastfm_status = format!("Error Last.fm: {e}");
                }
                Err(oneshot::error::TryRecvError::Empty) => self.lastfm_token_rx = Some(rx),
                Err(_) => {}
            }
        }

        if let Some(mut rx) = self.lastfm_session_rx.take() {
            match rx.try_recv() {
                Ok(Ok(sk)) => {
                    self.local_config.lastfm.session_key = Some(sk);
                    self.settings_ui.lastfm_token_pending = None;
                    self.settings_ui.lastfm_status = "Sesión de Last.fm guardada.".into();
                    self.persist_config();
                    let _ = self.cmd_tx.send(PlayerCommand::ReloadConfig);
                }
                Ok(Err(e)) => {
                    self.settings_ui.lastfm_status = format!("Error al obtener sesión: {e}");
                }
                Err(oneshot::error::TryRecvError::Empty) => self.lastfm_session_rx = Some(rx),
                Err(_) => {}
            }
        }
    }

    fn poll_os_integrations(&mut self, ctx: &egui::Context) {
        if let Some(ref hk) = self.hotkeys {
            for action in hk.poll_actions() {
                let cmd = match action {
                    HotkeyAction::PlayPause => PlayerCommand::PlayPause,
                    HotkeyAction::Next => PlayerCommand::Next,
                    HotkeyAction::Previous => PlayerCommand::Previous,
                    HotkeyAction::ThumbsUp => PlayerCommand::ToggleLike,
                    HotkeyAction::ThumbsDown => PlayerCommand::ToggleDislike,
                    HotkeyAction::VolumeUp => PlayerCommand::VolumeUp,
                    HotkeyAction::VolumeDown => PlayerCommand::VolumeDown,
                    HotkeyAction::VolumeMute => PlayerCommand::ToggleMute,
                    HotkeyAction::ToggleShuffle => PlayerCommand::ToggleShuffle,
                    HotkeyAction::ToggleRepeat => PlayerCommand::CycleRepeat,
                };
                let _ = self.cmd_tx.send(cmd);
            }
        }

        if let Some(ref tray) = self.tray {
            for action in tray.poll_actions() {
                match action {
                    TrayAction::Show => {
                        self.window_visible.store(true, Ordering::SeqCst);
                        ytmd_integrations::taskbar::show_window(self.hwnd);
                        #[cfg(not(windows))]
                        {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                        if let Some(ref tb) = self.taskbar {
                            tb.mark_needs_readd();
                        }
                    }
                    TrayAction::Hide => {
                        self.window_visible.store(false, Ordering::SeqCst);
                        #[cfg(not(windows))]
                        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                        ytmd_integrations::taskbar::hide_window(self.hwnd);
                        self.watch_overlay_open = false;
                        self.video_player.stop();
                        if !self.miniplayer_open {
                            self.images.clear();
                        }
                        ytmd_integrations::taskbar::trim_working_set();
                    }
                    TrayAction::ToggleMiniplayer => {
                        if self.miniplayer_open {
                            self.exit_miniplayer(ctx);
                        } else {
                            self.enter_miniplayer(ctx);
                        }
                    }
                    TrayAction::OpenMiniplayer => {
                        self.enter_miniplayer(ctx);
                        if let Some(ref tb) = self.taskbar {
                            tb.mark_needs_readd();
                        }
                    }
                }
            }
        }

        if let Some(ref mut tb) = self.taskbar {
            tb.update(self.player_state.track_state == ytmd_core::VideoState::Playing);
        }
    }

    fn enter_miniplayer(&mut self, ctx: &egui::Context) {
        let is_maximized = ctx.input(|i| i.viewport().maximized).unwrap_or(false);
        if !self.miniplayer_open && !is_maximized {
            let cur = ctx.screen_rect().size();
            if cur.x > 480.0 && cur.y > 300.0 {
                self.saved_normal_size = Some(cur);
            }
        }
        self.miniplayer_open = true;
        self.miniplayer_show_queue = false;
        self.watch_overlay_open = false;
        self.video_player.stop();
        let was_visible = self.window_visible.swap(true, Ordering::SeqCst);
        if !was_visible {
            ytmd_integrations::taskbar::show_window(self.hwnd);
            #[cfg(not(windows))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            #[cfg(not(windows))]
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            if let Some(ref tb) = self.taskbar {
                tb.mark_needs_readd();
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
            340.0, 190.0,
        )));

        #[cfg(windows)]
        {
            ytmd_integrations::taskbar::enter_miniplayer_window(
                self.hwnd,
                380.0,
                215.0,
                ctx.pixels_per_point(),
                12,
            );
            self.pending_miniplayer_resize = None;
            self.pending_miniplayer_resize_attempts = 0;
            self.pending_miniplayer_reposition = false;
            self.pending_clamp_to_work_area = 0;
        }

        #[cfg(not(windows))]
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(false));
            let target = egui::vec2(380.0, 215.0);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target));
            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(target));
            self.pending_miniplayer_resize = Some(target);
            self.pending_miniplayer_resize_attempts = 0;
            self.pending_miniplayer_reposition = true;
            self.pending_clamp_to_work_area = 0;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::AlwaysOnTop,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        ctx.request_repaint();
        self.sync_window_title(ctx);
    }

    fn exit_miniplayer(&mut self, ctx: &egui::Context) {
        self.miniplayer_open = false;
        self.pending_miniplayer_resize = None;
        self.pending_miniplayer_reposition = false;
        self.pending_miniplayer_resize_attempts = 0;
        self.pending_clamp_to_work_area = 0;
        let min_normal = egui::vec2(800.0, 600.0);
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(min_normal));

        #[cfg(windows)]
        {
            ytmd_integrations::taskbar::exit_miniplayer_window(self.hwnd);
        }

        #[cfg(not(windows))]
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
                f32::INFINITY,
                f32::INFINITY,
            )));
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::Normal,
            ));
            let restore = self
                .saved_normal_size
                .unwrap_or(egui::vec2(1180.0, 760.0))
                .max(min_normal);
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(restore));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }

        ctx.request_repaint();
        self.sync_window_title(ctx);
    }

    fn sync_window_title(&mut self, ctx: &egui::Context) {
        let desired = if let Some(ref v) = self.player_state.video_details {
            let title = v.title.trim();
            if !title.is_empty() {
                let author = v.author.trim();
                if !author.is_empty() {
                    format!("{title} — {author} | Youtube Music Desktop")
                } else {
                    format!("{title} | Youtube Music Desktop")
                }
            } else if self.miniplayer_open {
                "Youtube Music Desktop — Miniplayer".to_string()
            } else {
                "Youtube Music Desktop".to_string()
            }
        } else if self.miniplayer_open {
            "Youtube Music Desktop — Miniplayer".to_string()
        } else {
            "Youtube Music Desktop".to_string()
        };

        if desired != self.last_window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(desired.clone()));
            self.last_window_title = desired;
        }
    }

    fn persist_config(&self) {
        let _ = self.cmd_tx.send(PlayerCommand::ApplyPreferences(Box::new(
            self.local_config.clone(),
        )));
    }

    fn perform_logout(&mut self) {
        self.local_config.auth.youtube_cookie = None;
        self.local_config.auth.oauth_access_token = None;
        self.local_config.auth.oauth_refresh_token = None;
        self.local_config.auth.oauth_expires_at = None;
        self.settings_ui.account_info = None;
        clear_cached_account_info();
        self.views.library_loaded = false;
        self.views.library_data = LibraryData::default();
        self.profile_menu_open = false;
        self.persist_config();
        let _ = self.cmd_tx.send(PlayerCommand::Logout);
    }
}

impl eframe::App for YtmdApp {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.; 4]
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
        if cfg!(windows) && !self.fullscreen && !self.miniplayer_open && !self.extras.immersive {
            chrome::resize(ctx);
        }
    }
}
#[cfg(test)]
mod preview;
impl YtmdApp {
    fn handle_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.local_config.general.hide_to_tray_on_close
            && self.tray.is_some()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_main_window(ctx);
        }
    }
    fn hide_main_window(&mut self, _ctx: &egui::Context) {
        self.window_visible.store(false, Ordering::SeqCst);
        #[cfg(not(windows))]
        _ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        ytmd_integrations::taskbar::hide_window(self.hwnd);
        self.watch_overlay_open = false;
        self.video_player.stop();
        if !self.miniplayer_open {
            self.images.clear();
        }
        ytmd_integrations::taskbar::trim_working_set();
    }
    fn render(&mut self, ctx: &egui::Context) {
        self.handle_close(ctx);
        if self.nav == NavPage::Settings {
            if let Ok(current) = self.config.try_read() {
                self.local_config
                    .integrations
                    .companion_auth_tokens
                    .clone_from(&current.integrations.companion_auth_tokens);
            }
        }
        let scale = if self.miniplayer_open {
            1.
        } else {
            self.local_config.appearance.ui_scale.clamp(0.85, 1.35)
        };
        if (scale - ctx.zoom_factor()).abs() > 0.001 {
            ctx.set_zoom_factor(scale);
        }
        theme::set_display(ctx, &self.local_config);
        self.performance.frame(ctx);
        self.images.poll(ctx);
        self.poll_async_responses();
        self.poll_os_integrations(ctx);
        self.sync_window_title(ctx);
        if self.player_state.track_state == ytmd_core::VideoState::Playing {
            if let Some(v) = self.player_state.video_details.as_ref() {
                let index = (self.player_state.video_progress / v.duration_seconds.max(1) as f64
                    * self.extras.wave.len() as f64) as usize;
                if let Some(x) = self.extras.wave.get_mut(index) {
                    *x = x.max(self.audio.peak());
                }
            }
        }

        #[cfg(windows)]
        {
            if ytmd_integrations::taskbar::is_window_visible(self.hwnd)
                && !self.window_visible.load(Ordering::Relaxed)
            {
                self.window_visible.store(true, Ordering::SeqCst);
                if let Some(ref tb) = self.taskbar {
                    tb.mark_needs_readd();
                }
            }
        }

        // Adaptive repaint: fast while playing/loading when visible, relaxed when idle or hidden in tray
        let visible = self.window_visible.load(Ordering::Relaxed)
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        if !visible && !self.performance.hidden {
            self.images.clear();
        }
        self.performance.hidden = !visible;

        // On-demand video: only decode when watch overlay is open; stop immediately when closed
        if !self.watch_overlay_open || !visible {
            self.video_player.stop();
            self.video_stream_rx = None;
            self.video_requested_id = None;
        } else {
            if let Some(mut rx) = self.video_stream_rx.take() {
                match rx.try_recv() {
                    Ok(Ok((url, ua))) => {
                        if let Some(vid) = self.video_requested_id.clone() {
                            self.video_player.start_stream(
                                ctx.clone(),
                                vid,
                                url,
                                ua,
                                self.player_state.video_progress,
                            );
                        }
                    }
                    Ok(Err(e)) => {
                        self.video_player.set_error(Some(e));
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {
                        self.video_stream_rx = Some(rx);
                    }
                    Err(_) => {
                        self.video_player.set_loading(false);
                    }
                }
            }

            let current_vid = self
                .player_state
                .video_details
                .as_ref()
                .map(|v| v.id.clone());
            if current_vid != self.video_requested_id {
                self.video_requested_id = current_vid.clone();
                if let Some(vid) = current_vid {
                    self.video_player.stop();
                    self.video_player.set_loading(true);
                    let (tx, rx) = oneshot::channel();
                    self.video_stream_rx = Some(rx);
                    let _ = self.cmd_tx.send(PlayerCommand::ResolveVideoStream {
                        video_id: vid,
                        respond_to: tx,
                    });
                } else {
                    self.video_player.stop();
                }
            }

            self.video_player.sync_and_poll(
                ctx,
                self.player_state.video_progress,
                self.player_state.track_state == ytmd_core::VideoState::Playing,
                self.local_config.playback.speed,
            );
        }

        let is_active = self.player_state.track_state == ytmd_core::VideoState::Playing
            || self.player_state.track_state == ytmd_core::VideoState::Buffering
            || self.views.home_loading
            || self.views.explore_loading
            || self.views.search_loading
            || self.views.browse_loading;
        ctx.request_repaint_after(std::time::Duration::from_millis(if visible && is_active {
            250
        } else {
            1000
        }));

        if visible {
            self.performance
                .draw(ctx, self.images.usage(), &self.player_state);
            if self.miniplayer_open {
                if let Some(size) = self.pending_miniplayer_resize {
                    let screen = ctx.screen_rect();
                    if (screen.width() > 420.0 || screen.height() > 260.0)
                        && self.pending_miniplayer_resize_attempts < 5
                    {
                        self.pending_miniplayer_resize_attempts += 1;
                        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                            340.0, 190.0,
                        )));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                        ctx.request_repaint();
                    } else {
                        self.pending_miniplayer_resize = None;
                        self.pending_miniplayer_resize_attempts = 0;
                    }
                }
                if self.pending_miniplayer_resize.is_none() && self.pending_miniplayer_reposition {
                    self.pending_miniplayer_reposition = false;
                    #[cfg(windows)]
                    ytmd_integrations::taskbar::move_window_to_bottom_right(self.hwnd, 12);
                    #[cfg(not(windows))]
                    if let Some(mon) = ctx.input(|i| i.viewport().monitor_size) {
                        let win = ctx.screen_rect().size();
                        let pos = egui::pos2(
                            (mon.x - win.x - 12.0).max(0.0),
                            (mon.y - win.y - 48.0).max(0.0),
                        );
                        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
                    }
                }
                let has_queue = self
                    .player_state
                    .queue
                    .as_ref()
                    .is_some_and(|q| !q.items.is_empty());
                let prev_expanded = has_queue && self.miniplayer_show_queue;
                if self.local_config.hover_queue && has_queue {
                    let inside = ctx.input(|i| i.pointer.hover_pos().is_some());
                    if inside != self.extras.inside {
                        self.extras.inside = inside;
                        self.extras.hover = Some(Instant::now());
                    }
                    if let Some(t) = self.extras.hover {
                        if t.elapsed().as_millis() > 450 {
                            self.miniplayer_show_queue = inside;
                            self.extras.hover = None;
                        } else {
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        }
                    }
                }
                let mut want_exit = false;
                render_miniplayer(
                    ctx,
                    &mut want_exit,
                    &mut self.miniplayer_show_queue,
                    &self.player_state,
                    &mut self.images,
                    &self.cmd_tx,
                );
                let now_expanded = has_queue && self.miniplayer_show_queue;
                if prev_expanded != now_expanded {
                    #[cfg(windows)]
                    {
                        let new_h = if now_expanded { 460.0 } else { 215.0 };
                        ytmd_integrations::taskbar::resize_miniplayer_window(
                            self.hwnd,
                            380.0,
                            new_h,
                            ctx.pixels_per_point(),
                            12,
                            now_expanded,
                        );
                    }
                    #[cfg(not(windows))]
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(now_expanded));
                        if now_expanded {
                            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                                380.0, 300.0,
                            )));
                            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
                                380.0,
                                f32::INFINITY,
                            )));
                            self.pending_clamp_to_work_area = 2;
                            ctx.request_repaint();
                        } else {
                            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                                340.0, 190.0,
                            )));
                            ctx.send_viewport_cmd(egui::ViewportCommand::MaxInnerSize(egui::vec2(
                                380.0, 215.0,
                            )));
                        }
                    }
                }
                if self.pending_clamp_to_work_area > 0 {
                    self.pending_clamp_to_work_area -= 1;
                    if self.pending_clamp_to_work_area == 0 {
                        ytmd_integrations::taskbar::clamp_window_to_work_area(self.hwnd, 12);
                    } else {
                        ctx.request_repaint();
                    }
                }
                if want_exit {
                    self.exit_miniplayer(ctx);
                }
            } else {
                // Enforce 800x600 minimum size for the normal window (never affects miniplayer)
                let (is_max, is_min) = ctx.input(|i| {
                    let vp = i.viewport();
                    (vp.maximized.unwrap_or(false), vp.minimized.unwrap_or(false))
                });
                if !self.fullscreen && !is_max && !is_min {
                    let cur = ctx.screen_rect().size();
                    if cur.x > 0.0 && cur.y > 0.0 && (cur.x < 799.5 || cur.y < 599.5) {
                        let clamped = egui::vec2(cur.x.max(800.0), cur.y.max(600.0));
                        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(egui::vec2(
                            800.0, 600.0,
                        )));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(clamped));
                    }
                }

                // F11 Fullscreen toggle
                if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
                    self.fullscreen = !self.fullscreen;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                }

                // Dynamic Editorial Theme Palette (with cover-art accent extraction)
                let dynamic_accent = if self.local_config.appearance.dynamic_accent_from_cover {
                    self.player_state
                        .video_details
                        .as_ref()
                        .and_then(|v| v.best_thumbnail_url())
                        .and_then(|url| self.images.dominant_color(url))
                } else {
                    None
                };
                let mut palette = theme::ThemePalette::from_preset(
                    self.local_config.appearance.theme_preset,
                    dynamic_accent,
                    self.local_config.appearance.custom_accent_rgb,
                );
                self.apply_style(ctx, &mut palette);
                if self.last_applied_palette != Some(palette) {
                    theme::apply_palette(ctx, &palette);
                    self.last_applied_palette = Some(palette);
                }
                let ui_strings = i18n_strings(self.local_config.appearance.language);

                if (self.nav == NavPage::Lyrics && self.synced_lyrics.is_some()
                    || (self.nav == NavPage::NowPlaying
                        && (self.local_config.appearance.show_visualizer
                            || self.synced_lyrics.is_some())))
                    && self.player_state.track_state == ytmd_core::VideoState::Playing
                {
                    ctx.request_repaint_after(std::time::Duration::from_millis(16));
                }

                if ctx.input(|i| i.key_pressed(egui::Key::F10)) {
                    self.toggle_stage(ctx);
                }
                if self.extras.immersive {
                    self.stage(ctx, &palette);
                    render_auth_modal(ctx, &mut self.pending_auth);
                    return;
                }
                self.extras_window(ctx);
                let mut trigger_top_miniplayer = false;
                let mut trigger_direct_login = false;
                let mut trigger_top_search = false;
                let mut trigger_top_refresh = false;
                let mut trigger_nav_back = false;
                let mut profile_anchor_rect: Option<egui::Rect> = None;
                let prev_nav_before_frame = self.nav.clone();

                // Stream-Tube style full-width seamless Top Bar
                TopBottomPanel::top("top_bar")
                    .frame(
                        egui::Frame::new()
                            .fill(palette.bg_primary)
                            .inner_margin(egui::Margin::symmetric(12, 8)),
                    )
                    .show(ctx, |ui| {
                        let native = cfg!(windows) && !self.fullscreen;
                        let mut bar_w = ui.available_width();
                        if native {
                            let (width, close) = chrome::controls(ui, &palette);
                            if close {
                                if self.local_config.general.hide_to_tray_on_close
                                    && self.tray.is_some()
                                {
                                    self.hide_main_window(ctx);
                                } else {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                }
                            }
                            bar_w = width;
                        }
                        if bar_w < 985. {
                            let (rect, _) = ui
                                .allocate_exact_size(Vec2::new(bar_w, 30.0), egui::Sense::hover());
                            ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                                compact::header(
                                    ui,
                                    &palette,
                                    &mut self.nav,
                                    &mut self.views.search_query,
                                    &mut trigger_top_search,
                                    &mut trigger_nav_back,
                                    &mut trigger_top_miniplayer,
                                    &mut trigger_top_refresh,
                                );
                            });
                            return;
                        }
                        let bar_h = 38.0;
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(bar_w, bar_h), egui::Sense::hover());

                        let left_w = 270.0_f32.min(bar_w * 0.30);
                        let right_w = 270.0_f32.min(bar_w * 0.32);
                        let left_rect = egui::Rect::from_min_max(
                            bar_rect.min,
                            egui::pos2(bar_rect.left() + left_w, bar_rect.bottom()),
                        );
                        let right_rect = egui::Rect::from_min_max(
                            egui::pos2(bar_rect.right() - right_w, bar_rect.top()),
                            bar_rect.max,
                        );
                        let search_w = (bar_w - left_w - right_w - 108.0).clamp(220.0, 520.0);
                        let center_rect = egui::Rect::from_center_size(
                            bar_rect.center(),
                            Vec2::new(search_w, 36.0),
                        );

                        // LEFT: Hamburger menu, Back, Refresh, Stream Music logo
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(left_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if icons::icon_button(
                                    ui,
                                    34.0,
                                    palette.text_primary,
                                    palette.text_primary,
                                    "Mostrar / ocultar menú",
                                    icons::draw_menu,
                                )
                                .clicked()
                                {
                                    self.local_config.appearance.sidebar_collapsed =
                                        !self.local_config.appearance.sidebar_collapsed;
                                    self.persist_config();
                                }

                                let can_back = !self.nav_history.is_empty();
                                let back_col = if can_back {
                                    palette.text_primary
                                } else {
                                    palette.text_tertiary
                                };
                                if icons::icon_button(
                                    ui,
                                    34.0,
                                    back_col,
                                    palette.text_primary,
                                    "Atrás",
                                    icons::draw_back,
                                )
                                .clicked()
                                    && can_back
                                {
                                    trigger_nav_back = true;
                                }

                                if icons::icon_button(
                                    ui,
                                    34.0,
                                    palette.text_primary,
                                    palette.text_primary,
                                    "Actualizar",
                                    icons::draw_refresh,
                                )
                                .clicked()
                                {
                                    trigger_top_refresh = true;
                                }

                                ui.add_space(6.0);
                                let logo_clicked =
                                    icons::draw_stream_music_logo(ui, palette.accent).clicked();
                                let brand_resp = ui
                                    .horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        let r1 = ui.add(
                                            egui::Label::new(
                                                RichText::new("YouTube")
                                                    .color(palette.text_primary)
                                                    .size(16.0)
                                                    .strong(),
                                            )
                                            .sense(egui::Sense::click()),
                                        );
                                        let r2 = ui.add(
                                            egui::Label::new(
                                                RichText::new("Music")
                                                    .color(palette.accent)
                                                    .size(16.0)
                                                    .strong(),
                                            )
                                            .sense(egui::Sense::click()),
                                        );
                                        r1.clicked() || r2.clicked()
                                    })
                                    .inner;
                                if logo_clicked || brand_resp {
                                    self.nav = NavPage::Home;
                                }
                            },
                        );

                        // CENTER: Stream-Tube split pill search bar
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(center_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                let btn_w = 52.0;
                                let input_w = (center_rect.width() - btn_w).max(140.0);
                                let input_fill = palette.bg_surface;

                                egui::Frame::new()
                                    .fill(input_fill)
                                    .stroke(Stroke::new(1.0_f32, palette.border_subtle))
                                    .corner_radius(CornerRadius {
                                        nw: 18,
                                        sw: 18,
                                        ne: 0,
                                        se: 0,
                                    })
                                    .inner_margin(egui::Margin {
                                        left: 14,
                                        right: 8,
                                        top: 6,
                                        bottom: 6,
                                    })
                                    .show(ui, |ui| {
                                        ui.set_width(input_w - 24.0);
                                        ui.set_height(22.0);
                                        ui.horizontal(|ui| {
                                            let has_text = !self.views.search_query.is_empty();
                                            let edit_w = (ui.available_width()
                                                - if has_text { 22.0 } else { 0.0 })
                                            .max(80.0);
                                            let resp = ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.views.search_query,
                                                )
                                                .frame(false)
                                                .hint_text(
                                                    "Buscar canciones, álbumes, artistas o enlace",
                                                )
                                                .desired_width(edit_w),
                                            );
                                            if resp.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                                && !self.views.search_query.trim().is_empty()
                                            {
                                                trigger_top_search = true;
                                            }
                                            if has_text
                                                && ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new("×")
                                                                .color(palette.text_secondary)
                                                                .size(15.0),
                                                        )
                                                        .fill(Color32::TRANSPARENT),
                                                    )
                                                    .clicked()
                                            {
                                                self.views.search_query.clear();
                                            }
                                        });
                                    });

                                let (btn_rect, btn_resp) = ui.allocate_exact_size(
                                    Vec2::new(btn_w, 36.0),
                                    egui::Sense::click(),
                                );
                                let hover = theme::hover(ui, &btn_resp);
                                let btn_bg =
                                    theme::mix_color(palette.bg_elevated, palette.accent, hover);
                                let cap_radius = CornerRadius {
                                    nw: 0,
                                    sw: 0,
                                    ne: 18,
                                    se: 18,
                                };
                                ui.painter().rect_filled(btn_rect, cap_radius, btn_bg);
                                ui.painter().rect_stroke(
                                    btn_rect,
                                    cap_radius,
                                    Stroke::new(1.0_f32, palette.border_subtle),
                                    egui::StrokeKind::Inside,
                                );
                                let icon_r = egui::Rect::from_center_size(
                                    btn_rect.center(),
                                    Vec2::splat(22.),
                                );
                                icons::draw_search(ui.painter(), icon_r, theme::ink(btn_bg));
                                let search_label = if theme::display(ui.ctx()).english {
                                    "Search"
                                } else {
                                    "Buscar"
                                };
                                if btn_resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .on_hover_text(search_label)
                                    .clicked()
                                    && !self.views.search_query.trim().is_empty()
                                {
                                    trigger_top_search = true;
                                }
                            },
                        );

                        // RIGHT: Downloads, Miniplayer, Settings, Sign in / Profile pill
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .max_rect(right_rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let is_signed_in = self.local_config.auth.is_signed_in()
                                    || self.settings_ui.account_info.is_some();
                                if is_signed_in {
                                    let acc_name = self
                                        .settings_ui
                                        .account_info
                                        .as_ref()
                                        .map(|a| a.name.as_str())
                                        .filter(|s| !s.trim().is_empty())
                                        .unwrap_or("Conectado")
                                        .to_string();
                                    let initial = acc_name
                                        .chars()
                                        .next()
                                        .unwrap_or('U')
                                        .to_uppercase()
                                        .to_string();
                                    let avatar_url = self
                                        .settings_ui
                                        .account_info
                                        .as_ref()
                                        .and_then(|a| a.avatar_url.as_deref())
                                        .unwrap_or("")
                                        .to_string();
                                    let avatar_tex =
                                        self.images.get_or_request(&avatar_url).cloned();

                                    let pill_w = 126.0;
                                    let (pill_rect, pill_resp) = ui.allocate_exact_size(
                                        Vec2::new(pill_w, 34.0),
                                        egui::Sense::click(),
                                    );
                                    profile_anchor_rect = Some(pill_rect);
                                    ui.painter().rect_filled(
                                        pill_rect,
                                        CornerRadius::same(17),
                                        if pill_resp.hovered() || self.profile_menu_open {
                                            palette.bg_hover
                                        } else {
                                            palette.bg_elevated
                                        },
                                    );
                                    ui.painter().rect_stroke(
                                        pill_rect,
                                        CornerRadius::same(17),
                                        Stroke::new(1.0_f32, palette.border_subtle),
                                        egui::StrokeKind::Inside,
                                    );

                                    let av_size = 24.0;
                                    let av_center =
                                        egui::pos2(pill_rect.left() + 17.0, pill_rect.center().y);
                                    let av_rect = egui::Rect::from_center_size(
                                        av_center,
                                        Vec2::splat(av_size),
                                    );
                                    if let Some(ref tex) = avatar_tex {
                                        let mut child =
                                            ui.new_child(egui::UiBuilder::new().max_rect(av_rect));
                                        child.add(
                                            egui::Image::new(tex)
                                                .fit_to_exact_size(Vec2::splat(av_size))
                                                .corner_radius(CornerRadius::same(12)),
                                        );
                                    } else {
                                        ui.painter().circle_filled(
                                            av_center,
                                            av_size * 0.5,
                                            palette.accent,
                                        );
                                        ui.painter().text(
                                            av_center,
                                            egui::Align2::CENTER_CENTER,
                                            initial,
                                            egui::FontId::proportional(11.5),
                                            Color32::WHITE,
                                        );
                                    }
                                    // Green online indicator dot on avatar bottom-right
                                    ui.painter().circle_filled(
                                        egui::pos2(av_rect.right() - 2.0, av_rect.bottom() - 2.0),
                                        4.0,
                                        Color32::from_rgb(43, 166, 64),
                                    );
                                    ui.painter().circle_stroke(
                                        egui::pos2(av_rect.right() - 2.0, av_rect.bottom() - 2.0),
                                        4.0,
                                        Stroke::new(1.2_f32, palette.bg_elevated),
                                    );

                                    let name_rect = egui::Rect::from_min_max(
                                        egui::pos2(av_rect.right() + 7.0, pill_rect.top()),
                                        egui::pos2(pill_rect.right() - 10.0, pill_rect.bottom()),
                                    );
                                    let mut display_name = acc_name.clone();
                                    if display_name.chars().count() > 11 {
                                        display_name = format!(
                                            "{}…",
                                            display_name.chars().take(10).collect::<String>()
                                        );
                                    }
                                    ui.painter().with_clip_rect(name_rect).text(
                                        egui::pos2(name_rect.left(), name_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        display_name,
                                        egui::FontId::proportional(12.5),
                                        palette.text_primary,
                                    );
                                    if pill_resp
                                        .on_hover_text(format!("{acc_name} — Opciones de cuenta"))
                                        .clicked()
                                    {
                                        self.profile_menu_open = !self.profile_menu_open;
                                    }
                                } else {
                                    self.profile_menu_open = false;
                                    let login_label = if self.settings_ui.account_importing {
                                        "Conectando..."
                                    } else {
                                        if theme::display(ctx).english {
                                            "Sign in"
                                        } else {
                                            "Iniciar sesión"
                                        }
                                    };
                                    let (btn_rect, btn_resp) = ui.allocate_exact_size(
                                        Vec2::new(129.0, 34.0),
                                        egui::Sense::click(),
                                    );
                                    let fill = if btn_resp.hovered() {
                                        Color32::from_rgba_unmultiplied(
                                            palette.link.r(),
                                            palette.link.g(),
                                            palette.link.b(),
                                            26,
                                        )
                                    } else {
                                        Color32::TRANSPARENT
                                    };
                                    ui.painter().rect_filled(
                                        btn_rect,
                                        CornerRadius::same(17),
                                        fill,
                                    );
                                    ui.painter().rect_stroke(
                                        btn_rect,
                                        CornerRadius::same(17),
                                        Stroke::new(1.0_f32, palette.border_subtle),
                                        egui::StrokeKind::Inside,
                                    );
                                    let u_rect = egui::Rect::from_center_size(
                                        egui::pos2(btn_rect.left() + 19.0, btn_rect.center().y),
                                        Vec2::splat(18.0),
                                    );
                                    icons::draw_user(ui.painter(), u_rect, palette.link);
                                    ui.painter().text(
                                        egui::pos2(btn_rect.left() + 34.0, btn_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        login_label,
                                        egui::FontId::proportional(13.0),
                                        palette.link,
                                    );
                                    if btn_resp.clicked() && !self.settings_ui.account_importing {
                                        trigger_direct_login = true;
                                    }
                                }

                                // Settings icon button (circular highlight when active, like Stream-Tube)
                                let on_settings = self.nav == NavPage::Settings;
                                let (set_rect, set_resp) =
                                    ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::click());
                                if on_settings {
                                    ui.painter().circle_filled(
                                        set_rect.center(),
                                        17.0,
                                        palette.bg_elevated,
                                    );
                                } else if set_resp.hovered() {
                                    ui.painter().circle_filled(
                                        set_rect.center(),
                                        17.0,
                                        palette.bg_hover,
                                    );
                                }
                                icons::draw_settings(
                                    ui.painter(),
                                    set_rect.shrink(5.),
                                    if on_settings {
                                        palette.text_primary
                                    } else {
                                        palette.text_secondary
                                    },
                                );
                                if set_resp.on_hover_text("Configuración").clicked() {
                                    self.nav = NavPage::Settings;
                                }

                                // Downloads icon button
                                if icons::icon_button(
                                    ui,
                                    34.0,
                                    if self.nav == NavPage::Downloads {
                                        palette.accent
                                    } else {
                                        palette.text_secondary
                                    },
                                    palette.text_primary,
                                    "Descargas",
                                    icons::draw_download,
                                )
                                .clicked()
                                {
                                    self.nav = NavPage::Downloads;
                                    let _ = self.cmd_tx.send(PlayerCommand::LoadDownloads);
                                }

                                // Miniplayer icon button
                                if icons::icon_button(
                                    ui,
                                    34.0,
                                    if self.miniplayer_open {
                                        palette.accent
                                    } else {
                                        palette.text_secondary
                                    },
                                    palette.text_primary,
                                    "Miniplayer",
                                    icons::draw_miniplayer,
                                )
                                .clicked()
                                {
                                    trigger_top_miniplayer = true;
                                }
                            },
                        );
                    });

                if trigger_nav_back {
                    if let Some(prev) = self.nav_history.pop() {
                        self.nav = prev;
                    }
                }
                if trigger_top_search {
                    self.nav = NavPage::Search;
                    self.request_search();
                }
                if trigger_top_refresh {
                    match self.nav {
                        NavPage::Home => self.request_home(),
                        NavPage::Explore => self.request_explore(),
                        NavPage::Library => self.request_library(),
                        NavPage::History if self.extras.dashboard.visible => {
                            self.extras.dashboard.refresh()
                        }
                        NavPage::History | NavPage::LikedSongs => {
                            if self.local_config.auth.is_signed_in() {
                                self.request_library();
                            }
                        }
                        NavPage::Search => self.request_search(),
                        NavPage::Downloads => {
                            let _ = self.cmd_tx.send(PlayerCommand::LoadDownloads);
                        }
                        NavPage::Browse(ref bid) => {
                            let bid = bid.clone();
                            self.request_browse(bid);
                        }
                        _ => {}
                    }
                }

                let mut toggle_mini = false;
                let player_bar_resp = TopBottomPanel::bottom("player_bar")
                    .frame(egui::Frame::NONE.fill(palette.bg_primary))
                    .show(ctx, |ui| {
                        render_player_bar(
                            ui,
                            &self.player_state,
                            &self.extras.wave,
                            &self.sponsor_segments,
                            self.ab_repeat,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut toggle_mini,
                            &mut self.watch_overlay_open,
                        );
                    });
                if toggle_mini {
                    self.enter_miniplayer(ctx);
                }
                let bottom_bar_height = player_bar_resp.response.rect.height();

                let collapsed = self.local_config.appearance.sidebar_collapsed
                    || ctx.screen_rect().width() < 970.;
                SidePanel::left("sidebar")
                    .exact_width(if collapsed { 68. } else { 228. })
                    .frame(egui::Frame::NONE)
                    .resizable(false)
                    .show(ctx, |ui| {
                        let has_cookie = self.local_config.auth.is_signed_in();
                        let prev_nav = self.nav.clone();
                        let account_name = self
                            .settings_ui
                            .account_info
                            .as_ref()
                            .map(|a| a.name.as_str());
                        match render_sidebar(
                            ui,
                            &mut self.nav,
                            account_name,
                            has_cookie,
                            &self.views.library_data,
                            self.app_logo.as_ref(),
                            collapsed,
                            &palette,
                            &ui_strings,
                        ) {
                            SidebarAction::OpenAccountSettings => {
                                self.settings_ui.tab = SettingsTab::Account;
                            }
                            SidebarAction::OpenBrowse(bid) => {
                                self.request_browse(bid);
                            }
                            SidebarAction::QuickMood(mood) => {
                                self.views.search_query = mood;
                                self.nav = NavPage::Search;
                                self.request_search();
                            }
                            SidebarAction::None => {}
                        }
                        if self.nav != prev_nav {
                            match self.nav {
                                NavPage::Home if !self.views.home_loaded => self.request_home(),
                                NavPage::Explore if !self.views.explore_loaded => {
                                    self.request_explore()
                                }
                                NavPage::Library | NavPage::History | NavPage::LikedSongs
                                    if has_cookie && !self.views.library_loaded =>
                                {
                                    self.request_library()
                                }
                                NavPage::Downloads => {
                                    let _ = self.cmd_tx.send(PlayerCommand::LoadDownloads);
                                }
                                NavPage::Equalizer => {
                                    self.output_devices = ytmd_audio::list_output_devices();
                                }
                                _ => {}
                            }
                        }
                    });

                if !trigger_nav_back && self.nav != prev_nav_before_frame {
                    self.nav_history.push(prev_nav_before_frame);
                    if self.nav_history.len() > 24 {
                        self.nav_history.remove(0);
                    }
                }

                CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.bg_primary).inner_margin(egui::Margin::symmetric(if ctx.screen_rect().width()<600.{10}else{20},8)))
            .show(ctx, |ui| {
                self.fade_page(ui);
                let anim_time = if self.local_config.reduce_motion{0.}else{ctx.input(|i| i.time)};
                theme::paint_editorial_backdrop(
                    ui.painter(),
                    ui.max_rect(),
                    &palette,
                    anim_time,
                    self.local_config.appearance.ambient_backdrop,
                );

                if let Some((msg, shown_at)) = self.toast_message.clone() {
                    if shown_at.elapsed().as_secs_f32() < 4.5 {
                        egui::Frame::new()
                            .fill(palette.accent_soft)
                            .stroke(Stroke::new(1.0_f32, palette.accent))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(egui::Margin::symmetric(12, 6))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(msg)
                                        .color(palette.text_primary)
                                        .size(12.5),
                                );
                            });
                        ui.add_space(6.0);
                    } else {
                        self.toast_message = None;
                    }
                }

                if let Some(err) = self.views.status_error.clone() {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("⚠ {err}")).color(theme::ACCENT_RED));
                        if ui.small_button("Cerrar").clicked() {
                            self.views.status_error = None;
                        }
                    });
                    ui.add_space(6.0);
                }

                let mut refresh = false;
                let mut browse_req: Option<String> = None;
                let mut trigger_search = false;
                let mut mood_search: Option<String> = None;

                let content_page=self.nav.clone();
                match self.nav.clone() {
                    NavPage::Home => {
                        let eyebrow = self
                            .settings_ui
                            .account_info
                            .as_ref()
                            .map(|a| a.name.as_str());
                        render_shelves(
                            ui,
                            "Inicio",
                            eyebrow,
                            true,
                            &self.views.home_shelves,
                            if self.local_config.hide_home_shortcuts { &[] } else if self.local_config.home_favorites { &self.local_liked } else { &self.local_history },
                            self.views.home_loading,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut self.nav,
                            &mut refresh,
                            &mut browse_req,
                            &mut mood_search,
                        );
                        if refresh {
                            self.request_home();
                        }
                    }
                    NavPage::Explore => {
                        render_shelves(
                            ui,
                            "Explorar",
                            None,
                            false,
                            &self.views.explore_shelves,
                            &[],
                            self.views.explore_loading,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut self.nav,
                            &mut refresh,
                            &mut browse_req,
                            &mut mood_search,
                        );
                        if refresh {
                            self.request_explore();
                        }
                    }
                    NavPage::History => {
                        self.history_page(ui,&palette);
                    }
                    NavPage::LikedSongs => {
                        let has_cookie = self.local_config.auth.is_signed_in();
                        let mut open_login = false;
                        render_liked_songs(
                            ui,
                            &self.local_liked,
                            &self.views.library_data.liked_songs,
                            has_cookie,
                            self.views.library_loading,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut refresh,
                            &mut open_login,
                        );
                        if open_login {
                            self.request_browser_login();
                        } else if refresh && has_cookie {
                            self.request_library();
                        }
                    }
                    NavPage::Library => {
                        let has_cookie = self.local_config.auth.is_signed_in();
                        let mut open_login = false;
                        render_library(
                            ui,
                            &mut self.views,
                            has_cookie,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut self.nav,
                            &mut refresh,
                            &mut browse_req,
                            &mut open_login,
                        );
                        if open_login {
                            self.request_browser_login();
                        } else if refresh {
                            self.request_library();
                        }
                    }
                    NavPage::Search => {
                        render_search(
                            ui,
                            &mut self.views,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                            &mut self.nav,
                            &mut trigger_search,
                            &mut browse_req,
                        );
                        if trigger_search {
                            self.request_search();
                        }
                    }
                    NavPage::Browse(_) => {
                        render_browse(
                            ui,
                            &self.views,
                            &self.player_state,
                            &palette,
                            &mut self.images,
                            &self.cmd_tx,
                        );
                    }
                    NavPage::Downloads => {
                        let dl_dir = self.local_config.downloads_dir_path();
                        studio_views::render_downloads_view(
                            ui,
                            &self.downloads,
                            &dl_dir,
                            &palette,
                            &ui_strings,
                            &mut self.images,
                            &self.cmd_tx,
                        );
                    }
                    NavPage::NowPlaying => {
                        if ui.add(egui::Button::new(if theme::display(ctx).english{"Immersive view    F10"}else{"Vista inmersiva    F10"}).corner_radius(14.).fill(palette.bg_pill).min_size(egui::vec2(155.,28.))).clicked(){self.toggle_stage(ctx);}
                        let spec = if self.local_config.appearance.show_visualizer {self.audio.visualizer_spectrum()}else{Default::default()};
                        studio_views::render_now_playing(
                            ui,
                            &self.player_state,
                            self.synced_lyrics.as_ref(),
                            self.views.lyrics.as_deref(),
                            &spec,
                            &self.sponsor_segments,
                            &mut self.ab_repeat,
                            self.sleep_remaining_secs,
                            &self.downloads,
                            &mut self.local_config,
                            &palette,
                            &ui_strings,
                            &mut self.images,
                            &self.cmd_tx,
                        );
                    }
                    NavPage::Equalizer => {
                        studio_views::render_equalizer_view(
                            ui,
                            &mut self.local_config,
                            &self.output_devices,
                            &palette,
                            &self.cmd_tx,
                        );
                    }
                    NavPage::Queue => {
                        render_queue(ui, &self.player_state, &palette, &mut self.images, &self.cmd_tx);
                    }
                    NavPage::Lyrics => {
                        studio_views::render_karaoke_lyrics_panel(
                            ui,
                            &self.player_state,
                            self.synced_lyrics.as_ref(),
                            self.views.lyrics.as_deref(),
                            &mut self.local_config,
                            &palette,
                            &ui_strings,
                            &self.cmd_tx,
                        );
                    }
                    NavPage::Settings => {
                        ui.horizontal_wrapped(|ui|{
                            if ui.button("Personalizar reproductor").clicked(){self.extras.options=true;}
                            if ui.button("Rendimiento    Ctrl+Shift+P").clicked(){self.performance.open=true;}
                        });
                        let previous_tokens=self.local_config.integrations.companion_auth_tokens.clone();
                        let acts = render_settings(ui, &mut self.local_config, &mut self.settings_ui, &palette);
                        if acts.save_config {
                            let removed_ids: Vec<String> = previous_tokens
                                .into_iter()
                                .filter(|old| {
                                    !self
                                        .local_config
                                        .integrations
                                        .companion_auth_tokens
                                        .iter()
                                        .any(|t| t.id == old.id)
                                })
                                .map(|old| old.id)
                                .collect();
                            if !removed_ids.is_empty() {
                                let cfg_arc = self.config.clone();
                                self.rt.spawn(async move {
                                    {
                                        let mut cfg = cfg_arc.write().await;
                                        cfg.integrations
                                            .companion_auth_tokens
                                            .retain(|t| !removed_ids.iter().any(|id| id == &t.id));
                                    }
                                    for id in removed_ids {
                                        let key = format!("ytmdesktop-rs:remote:{id}");
                                        let _ = tokio::task::spawn_blocking(move || {
                                            if let Err(e) =
                                                ytmd_integrations::vault::delete_secret(&key)
                                            {
                                                tracing::warn!(%e, "No se pudo borrar la credencial");
                                            }
                                        })
                                        .await;
                                    }
                                });
                            }
                            self.persist_config();
                        }
                        if acts.open_ytm_login {
                            let _ = open_url_in_browser("https://music.youtube.com");
                        }
                        if acts.open_google_console {
                            let _ = open_url_in_browser(
                                "https://console.cloud.google.com/apis/credentials",
                            );
                        }
                        if acts.start_browser_login {
                            self.request_browser_login();
                        }
                        if acts.start_oauth_web_login {
                            self.request_oauth_web_login();
                        }
                        if acts.logout {
                            self.perform_logout();
                        }
                        if acts.verify_and_import_account {
                            if self.local_config.auth.has_oauth()
                                && self.settings_ui.cookie_draft.trim().is_empty()
                            {
                                self.request_library();
                            } else {
                                let input = if self.settings_ui.cookie_draft.trim().is_empty() {
                                    self.local_config
                                        .auth
                                        .youtube_cookie
                                        .clone()
                                        .unwrap_or_default()
                                } else {
                                    self.settings_ui.cookie_draft.clone()
                                };
                                self.request_verify_and_import(input);
                            }
                        }
                        if acts.check_updates {crate::updates::check(&self.rt);}
                        if acts.update_cookie {
                            let _ = self.cmd_tx.send(PlayerCommand::UpdateCookie(
                                self.local_config.auth.youtube_cookie.clone(),
                            ));
                            self.views.library_loaded = false;
                            self.views.library_data = LibraryData::default();
                        }
                        if acts.reload_integrations {
                            let _ = self.cmd_tx.send(PlayerCommand::ReloadConfig);
                        }
                        if acts.reload_hotkeys {
                            if let Some(ref mut hm) = self.hotkeys {
                                hm.reload(&self.local_config.shortcuts);
                            }
                        }
                        if acts.lastfm_start_auth {
                            let client = LastFmClient::new(
                                self.local_config.lastfm.api_key.clone(),
                                self.local_config.lastfm.api_secret.clone(),
                                None,
                            );
                            let (tx, rx) = oneshot::channel();
                            self.lastfm_token_rx = Some(rx);
                            self.rt.spawn(async move {
                                let _ = tx.send(client.get_token().await.map_err(|e| e.to_string()));
                            });
                        }
                        if acts.lastfm_complete_auth {
                            if let Some(token) = self.settings_ui.lastfm_token_pending.clone() {
                                let client = LastFmClient::new(
                                    self.local_config.lastfm.api_key.clone(),
                                    self.local_config.lastfm.api_secret.clone(),
                                    None,
                                );
                                let (tx, rx) = oneshot::channel();
                                self.lastfm_session_rx = Some(rx);
                                self.rt.spawn(async move {
                                    let _ = tx.send(
                                        client.get_session(&token).await.map_err(|e| e.to_string()),
                                    );
                                });
                            }
                        }
                    }
                }

                if browse_req.is_some() || mood_search.is_some(){
                    self.nav_history.push(content_page);if self.nav_history.len()>24 {self.nav_history.remove(0);}
                }
                if let Some(bid) = browse_req {
                    self.request_browse(bid);
                }
                if let Some(mood) = mood_search {
                    self.views.search_query = mood;
                    self.nav = NavPage::Search;
                    self.request_search();
                }
            });

                watch_overlay::render_watch_overlay(
                    ctx,
                    &mut self.watch_overlay_open,
                    &self.player_state,
                    &self.video_player,
                    &mut self.images,
                    &self.cmd_tx,
                    bottom_bar_height,
                );
                if trigger_top_miniplayer {
                    self.enter_miniplayer(ctx);
                }
                if trigger_direct_login {
                    self.request_browser_login();
                }
                if self.profile_menu_open {
                    if let Some(anchor) = profile_anchor_rect {
                        let menu_w = 210.0;
                        let menu_pos =
                            egui::pos2((anchor.right() - menu_w).max(8.0), anchor.bottom() + 6.0);
                        let area_resp = egui::Area::new(egui::Id::new("profile_dropdown_menu"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(menu_pos)
                            .show(ctx, |ui| {
                                egui::Frame::new()
                                    .fill(theme::BG_ELEVATED)
                                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(10.0)
                                    .show(ui, |ui| {
                                        ui.set_width(menu_w - 20.0);
                                        if let Some(ref acc) = self.settings_ui.account_info {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&acc.name)
                                                        .color(theme::TEXT_PRIMARY)
                                                        .size(13.5)
                                                        .strong(),
                                                )
                                                .truncate(),
                                            );
                                            if let Some(ref handle) = acc.handle {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(handle)
                                                            .color(theme::TEXT_SECONDARY)
                                                            .size(11.5),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        } else {
                                            ui.label(
                                                RichText::new("Cuenta conectada")
                                                    .color(theme::TEXT_PRIMARY)
                                                    .size(13.5)
                                                    .strong(),
                                            );
                                        }
                                        ui.add_space(6.0);
                                        ui.separator();
                                        ui.add_space(4.0);

                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Configuración de cuenta")
                                                        .color(theme::TEXT_PRIMARY)
                                                        .size(12.5),
                                                )
                                                .fill(Color32::TRANSPARENT)
                                                .min_size(Vec2::new(ui.available_width(), 28.0)),
                                            )
                                            .clicked()
                                        {
                                            self.nav = NavPage::Settings;
                                            self.settings_ui.tab = SettingsTab::Account;
                                            self.profile_menu_open = false;
                                        }

                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Cerrar sesión")
                                                        .color(theme::ACCENT_RED)
                                                        .size(12.5)
                                                        .strong(),
                                                )
                                                .fill(Color32::from_rgba_unmultiplied(
                                                    255, 0, 51, 18,
                                                ))
                                                .corner_radius(CornerRadius::same(6))
                                                .min_size(Vec2::new(ui.available_width(), 30.0)),
                                            )
                                            .clicked()
                                        {
                                            self.perform_logout();
                                        }
                                    });
                            });

                        let menu_rect = area_resp.response.rect;
                        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                        let clicked_outside = ctx.input(|i| {
                            i.pointer.any_pressed()
                                && i.pointer
                                    .interact_pos()
                                    .is_some_and(|p| !menu_rect.contains(p) && !anchor.contains(p))
                        });
                        if esc || clicked_outside {
                            self.profile_menu_open = false;
                        }
                    } else {
                        self.profile_menu_open = false;
                    }
                }
            }
        }

        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
            self.command_palette_open = !self.command_palette_open;
            if self.command_palette_open {
                self.command_palette_query.clear();
            }
        }
        if self.command_palette_open {
            self.render_command_palette(ctx);
        }

        crate::updates::prompt(ctx, &mut self.local_config.general.hide_to_tray_on_close);
        render_auth_modal(ctx, &mut self.pending_auth);
    }
}

impl YtmdApp {
    fn record_local_like(&mut self, video: &ytmd_core::VideoDetails, liked: bool) {
        if video.id.is_empty() {
            return;
        }
        self.local_liked.retain(|item| item.video_id != video.id);
        if liked {
            let item = ytmd_core::PlayerQueueItem {
                thumbnails: video.thumbnails.clone(),
                title: video.title.clone(),
                author: video.author.clone(),
                duration: theme::format_duration(video.duration_seconds),
                duration_seconds: video.duration_seconds,
                selected: false,
                video_id: video.id.clone(),
                album: video.album.clone(),
                album_id: video.album_id.clone(),
                channel_id: None,
                counterparts: None,
            };
            self.local_liked.insert(0, item);
            if self.local_liked.len() > 500 {
                self.local_liked.truncate(500);
            }
        }
        save_local_liked(&self.local_liked);
    }

    fn record_local_history(&mut self, video: &ytmd_core::VideoDetails) {
        if video.id.is_empty() {
            return;
        }
        self.local_history.retain(|item| item.video_id != video.id);
        let item = ytmd_core::PlayerQueueItem {
            thumbnails: video.thumbnails.clone(),
            title: video.title.clone(),
            author: video.author.clone(),
            duration: theme::format_duration(video.duration_seconds),
            duration_seconds: video.duration_seconds,
            selected: false,
            video_id: video.id.clone(),
            album: video.album.clone(),
            album_id: video.album_id.clone(),
            channel_id: None,
            counterparts: None,
        };
        self.local_history.insert(0, item);
        if self.local_history.len() > 200 {
            self.local_history.truncate(200);
        }
        save_local_history(&self.local_history);
    }
}

fn cached_account_path() -> std::path::PathBuf {
    AppConfig::data_dir().join("account_info.json")
}

fn load_cached_account_info() -> Option<AccountInfo> {
    std::fs::read_to_string(cached_account_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn save_cached_account_info(acc: &AccountInfo) {
    let path = cached_account_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(acc) {
        let _ = std::fs::write(path, json);
    }
}

fn clear_cached_account_info() {
    let _ = std::fs::remove_file(cached_account_path());
}

fn local_liked_path() -> std::path::PathBuf {
    AppConfig::data_dir().join("liked_songs.json")
}

fn load_local_liked() -> Vec<ytmd_core::PlayerQueueItem> {
    let path = local_liked_path();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_local_liked(items: &[ytmd_core::PlayerQueueItem]) {
    let path = local_liked_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, json);
    }
}

fn local_history_path() -> std::path::PathBuf {
    AppConfig::data_dir().join("history.json")
}

fn load_local_history() -> Vec<ytmd_core::PlayerQueueItem> {
    let path = local_history_path();
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_local_history(items: &[ytmd_core::PlayerQueueItem]) {
    let path = local_history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, json);
    }
}

pub fn open_url_in_browser(url: &str) -> std::io::Result<()> {
    ytmd_integrations::open_http_url(url)
}
