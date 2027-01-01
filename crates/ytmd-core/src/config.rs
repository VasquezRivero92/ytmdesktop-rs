use crate::i18n::AppLanguage;
use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemePreset {
    #[default]
    EditorialNoir,
    CrimsonStudio,
    NordicSlate,
    WarmPaper,
    AmoledPitch,
    SynthDusk,
}

impl ThemePreset {
    pub fn all() -> &'static [ThemePreset] {
        &[
            Self::EditorialNoir,
            Self::CrimsonStudio,
            Self::NordicSlate,
            Self::WarmPaper,
            Self::AmoledPitch,
            Self::SynthDusk,
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::EditorialNoir => "Editorial Noir",
            Self::CrimsonStudio => "Crimson Studio",
            Self::NordicSlate => "Nordic Slate",
            Self::WarmPaper => "Warm Paper (Light)",
            Self::AmoledPitch => "AMOLED Pitch",
            Self::SynthDusk => "Synth Dusk",
        }
    }

    pub fn is_light(&self) -> bool {
        matches!(self, Self::WarmPaper)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TrayIconStyle {
    #[default]
    Auto = 0,
    White = 1,
    Black = 2,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub hide_to_tray_on_close: bool,
    pub show_notification_on_song_change: bool,
    pub start_minimized: bool,
    pub autostart: bool,
    pub downloads_dir: Option<String>,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            hide_to_tray_on_close: true,
            show_notification_on_song_change: true,
            start_minimized: false,
            autostart: false,
            downloads_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    pub always_show_volume_slider: bool,
    pub tray_icon_style: TrayIconStyle,
    pub ui_scale: f32,
    pub theme_preset: ThemePreset,
    pub dynamic_accent_from_cover: bool,
    pub custom_accent_rgb: Option<[u8; 3]>,
    pub show_visualizer: bool,
    pub ambient_backdrop: bool,
    pub sidebar_collapsed: bool,
    pub language: AppLanguage,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            always_show_volume_slider: false,
            tray_icon_style: TrayIconStyle::Auto,
            ui_scale: 1.0,
            theme_preset: ThemePreset::EditorialNoir,
            dynamic_accent_from_cover: false,
            custom_accent_rgb: None,
            show_visualizer: true,
            ambient_backdrop: false,
            sidebar_collapsed: false,
            language: AppLanguage::Es,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackConfig {
    pub continue_where_you_left_off: bool,
    pub continue_where_you_left_off_paused: bool,
    pub ratio_volume: bool,
    pub speed: f32,
    pub normalize_volume: bool,
    pub gapless_prefetch: bool,
    pub crossfade_secs: f32,
    pub sponsorblock_enabled: bool,
    pub skip_silence: bool,
    pub keep_screen_awake: bool,
    pub hide_explicit: bool,
    pub output_device: Option<String>,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        Self {
            continue_where_you_left_off: true,
            continue_where_you_left_off_paused: true,
            ratio_volume: true,
            speed: 1.0,
            normalize_volume: false,
            gapless_prefetch: true,
            crossfade_secs: 0.0,
            sponsorblock_enabled: true,
            skip_silence: false,
            keep_screen_awake: false,
            hide_explicit: false,
            output_device: None,
        }
    }
}

pub const EQ_BAND_FREQS: [f32; 10] = [
    32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

pub const EQ_BAND_LABELS: [&str; 10] = [
    "32", "64", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EqualizerConfig {
    pub enabled: bool,
    pub preset_name: String,
    pub bands_db: [f32; 10],
}

impl Default for EqualizerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset_name: "Flat".to_string(),
            bands_db: [0.0; 10],
        }
    }
}

impl EqualizerConfig {
    pub fn presets() -> &'static [(&'static str, [f32; 10])] {
        &[
            ("Flat", [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            (
                "Bass Boost",
                [6.0, 5.0, 4.0, 2.0, 0.5, 0.0, 0.0, 0.5, 1.0, 1.0],
            ),
            (
                "Vocal",
                [-2.0, -1.5, 0.0, 2.5, 4.0, 4.0, 2.5, 1.0, 0.0, -1.0],
            ),
            ("Rock", [4.0, 3.0, 1.5, 0.0, -1.0, 0.5, 2.5, 3.5, 4.0, 3.0]),
            ("Pop", [-1.0, 1.5, 3.0, 3.5, 2.0, 0.0, -1.0, 1.0, 2.5, 3.0]),
            (
                "Electronic",
                [5.0, 4.0, 1.5, 0.0, -1.5, 1.0, 2.0, 3.5, 4.5, 5.0],
            ),
            ("Jazz", [2.5, 2.0, 1.0, 1.5, -1.0, -1.0, 0.5, 1.5, 2.5, 3.0]),
            (
                "Acoustic",
                [3.0, 2.5, 1.5, 0.5, 1.5, 1.5, 2.0, 2.5, 2.0, 1.5],
            ),
            (
                "Late Night",
                [-3.0, -1.5, 0.5, 2.0, 2.5, 2.0, 1.0, 0.0, -1.5, -2.5],
            ),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NetworkConfig {
    pub proxy_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ListenBrainzConfig {
    pub enabled: bool,
    pub server_url: String,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub user_token: String,
}

impl Default for ListenBrainzConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: "https://api.listenbrainz.org".to_string(),
            user_token: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsConfig {
    pub use_lrclib: bool,
    pub per_song_offsets_ms: HashMap<String, i64>,
}

impl Default for LyricsConfig {
    fn default() -> Self {
        Self {
            use_lrclib: true,
            per_song_offsets_ms: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompanionAuthToken {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    #[serde(default)]
    #[cfg_attr(windows, serde(skip_serializing))]
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationsConfig {
    pub companion_server_enabled: bool,
    pub companion_server_port: u16,
    pub companion_server_allow_lan: bool,
    pub companion_server_cors_wildcard: bool,
    pub companion_server_auth_window_enabled: bool,
    pub companion_auth_tokens: Vec<CompanionAuthToken>,
    pub discord_presence_enabled: bool,
    pub lastfm_enabled: bool,
    pub enhanced_media_service_enabled: bool,
}

impl Default for IntegrationsConfig {
    fn default() -> Self {
        Self {
            companion_server_enabled: false,
            companion_server_port: 9863,
            companion_server_allow_lan: false,
            companion_server_cors_wildcard: false,
            companion_server_auth_window_enabled: true,
            companion_auth_tokens: Vec::new(),
            discord_presence_enabled: false,
            lastfm_enabled: false,
            enhanced_media_service_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ShortcutsConfig {
    pub play_pause: String,
    pub next: String,
    pub previous: String,
    pub thumbs_up: String,
    pub thumbs_down: String,
    pub volume_up: String,
    pub volume_down: String,
    pub volume_mute: String,
    pub toggle_shuffle: String,
    pub toggle_repeat: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StateConfig {
    pub last_video_id: Option<String>,
    pub last_playlist_id: Option<String>,
    pub last_position_secs: f64,
    pub volume: u8,
    pub muted: bool,
}

impl Default for StateConfig {
    fn default() -> Self {
        Self {
            last_video_id: None,
            last_playlist_id: None,
            last_position_secs: 0.0,
            volume: 80,
            muted: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LastFmConfig {
    pub api_key: String,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub api_secret: String,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub session_key: Option<String>,
    pub scrobble_percent: u8,
}

impl Default for LastFmConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            api_secret: String::new(),
            session_key: None,
            scrobble_percent: 50,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AuthConfig {
    #[cfg_attr(windows, serde(skip_serializing))]
    pub youtube_cookie: Option<String>,
    pub oauth_client_id: String,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub oauth_client_secret: String,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub oauth_access_token: Option<String>,
    #[cfg_attr(windows, serde(skip_serializing))]
    pub oauth_refresh_token: Option<String>,
    pub oauth_expires_at: Option<i64>,
}

impl AuthConfig {
    pub fn has_oauth(&self) -> bool {
        self.oauth_access_token
            .as_deref()
            .map(|t| !t.trim().is_empty())
            .unwrap_or(false)
            || self
                .oauth_refresh_token
                .as_deref()
                .map(|t| !t.trim().is_empty())
                .unwrap_or(false)
    }

    pub fn has_cookie(&self) -> bool {
        self.youtube_cookie
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false)
    }

    pub fn is_signed_in(&self) -> bool {
        self.has_oauth() || self.has_cookie()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AppConfig {
    pub device_profiles: HashMap<String, EqualizerConfig>,
    pub backdrop: u8,
    pub alt_font: bool,
    pub hover_queue: bool,
    pub reduce_motion: bool,
    pub hide_featured: bool,
    pub home_favorites: bool,
    pub hide_home_shortcuts: bool,
    pub glass_opacity: Option<u8>,
    pub smart_mix: bool,
    pub mix_beats: Option<u8>,
    pub private_listening: bool,
    pub general: GeneralConfig,
    pub appearance: AppearanceConfig,
    pub playback: PlaybackConfig,
    pub equalizer: EqualizerConfig,
    pub integrations: IntegrationsConfig,
    pub shortcuts: ShortcutsConfig,
    pub state: StateConfig,
    pub lastfm: LastFmConfig,
    pub listenbrainz: ListenBrainzConfig,
    pub network: NetworkConfig,
    pub lyrics: LyricsConfig,
    pub auth: AuthConfig,
}

#[derive(Debug, Clone)]
pub struct ConfigLoadOutcome {
    pub config: AppConfig,
    pub warning: Option<String>,
    pub quarantined_path: Option<PathBuf>,
}

impl AppConfig {
    pub fn beats(&self) -> u8 {
        self.mix_beats
            .filter(|n| matches!(*n, 4 | 8 | 16))
            .unwrap_or(8)
    }
    pub fn mix_duration(beats: u8, bpm: f32) -> Option<f32> {
        (70.0..=180.0)
            .contains(&bpm)
            .then(|| (60.0 * f32::from(beats) / bpm).clamp(1.0, 12.0))
    }
    pub fn switch_device(&mut self, dev: Option<String>) {
        let old = self.playback.output_device.clone().unwrap_or_default();
        self.device_profiles.insert(old, self.equalizer.clone());
        self.equalizer = self
            .device_profiles
            .get(&dev.clone().unwrap_or_default())
            .cloned()
            .unwrap_or_default();
        self.playback.output_device = dev;
    }
    pub fn config_dir() -> PathBuf {
        ProjectDirs::from("com", "ytmdesktop", "ytmdesktop-rs")
            .map(|dirs| dirs.config_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".ytmdesktop-rs"))
    }

    pub fn data_dir() -> PathBuf {
        ProjectDirs::from("com", "ytmdesktop", "ytmdesktop-rs")
            .map(|dirs| dirs.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(".ytmdesktop-rs/data"))
    }

    pub fn downloads_dir_path(&self) -> PathBuf {
        if let Some(ref custom) = self.general.downloads_dir {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        Self::data_dir().join("downloads")
    }

    pub fn default_config_path() -> PathBuf {
        Self::config_dir().join("config.json")
    }

    pub fn load() -> Result<Self> {
        Self::load_from_path(&Self::default_config_path())
    }

    pub fn load_with_recovery() -> ConfigLoadOutcome {
        Self::load_from_path_with_recovery(&Self::default_config_path())
    }

    pub fn load_from_path_with_recovery(path: &Path) -> ConfigLoadOutcome {
        if !path.exists() {
            return ConfigLoadOutcome {
                config: Self::default(),
                warning: None,
                quarantined_path: None,
            };
        }

        match Self::load_from_path(path) {
            Ok(config) => ConfigLoadOutcome {
                config,
                warning: None,
                quarantined_path: None,
            },
            Err(load_err) => {
                let quarantined_path = quarantine_corrupt_config(path);
                let backup_path = path.with_extension("bak.json");
                if backup_path.exists() {
                    if let Ok(backup_cfg) = Self::load_from_path(&backup_path) {
                        let q_desc = quarantined_path
                            .as_ref()
                            .map(|p| format!(" (respaldo en cuarentena: {})", p.display()))
                            .unwrap_or_default();
                        return ConfigLoadOutcome {
                            config: backup_cfg,
                            warning: Some(format!(
                                "Configuración dañada ({load_err}); se restauró el último respaldo válido{q_desc}."
                            )),
                            quarantined_path,
                        };
                    }
                }

                let q_desc = quarantined_path
                    .as_ref()
                    .map(|p| format!(" Archivo original movido a {}.", p.display()))
                    .unwrap_or_default();
                ConfigLoadOutcome {
                    config: Self::default(),
                    warning: Some(format!(
                        "No se pudo cargar la configuración ({load_err}); se aplicaron valores seguros.{q_desc}"
                    )),
                    quarantined_path,
                }
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to_path(&Self::default_config_path())
    }

    /// Serializes a redacted copy of `AppConfig` with all secret fields cleared.
    ///
    /// Platform policy: on Windows, secret fields carry `#[cfg_attr(windows, serde(skip_serializing))]`
    /// and live in the OS Credential Manager (DPAPI). On auxiliary non-Windows runners (e.g. Linux CI)
    /// without an integrated OS vault, any public/diagnostic serialization must use this method.
    pub fn to_redacted_json(&self) -> serde_json::Result<String> {
        let mut redacted = self.clone();
        redacted.auth.youtube_cookie = None;
        redacted.auth.oauth_access_token = None;
        redacted.auth.oauth_refresh_token = None;
        redacted.auth.oauth_client_secret.clear();
        redacted.lastfm.api_secret.clear();
        redacted.lastfm.session_key = None;
        redacted.listenbrainz.user_token.clear();
        for entry in &mut redacted.integrations.companion_auth_tokens {
            entry.token.clear();
        }
        serde_json::to_string_pretty(&redacted)
    }

    pub fn load_from_path(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("Failed to read config from {}", path.display()))?;
        let cfg: Self = serde_json::from_str(&raw)
            .with_context(|| format!("Failed to parse config from {}", path.display()))?;
        Ok(cfg)
    }

    pub fn save_to_path(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create config dir {}", parent.display()))?;
        }
        if path.exists() {
            let backup_path = path.with_extension("bak.json");
            let _ = std::fs::copy(path, &backup_path);
        }
        let serialized = serde_json::to_string_pretty(self)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        std::io::Write::write_all(&mut temp, serialized.as_bytes())?;
        temp.as_file().sync_all()?;
        // A Windows reader can temporarily prevent replacing an open file.
        let mut attempt = 0;
        loop {
            match temp.persist(path) {
                Ok(_) => return Ok(()),
                Err(err)
                    if cfg!(windows)
                        && attempt < 4
                        && matches!(err.error.raw_os_error(), Some(5 | 32 | 33)) =>
                {
                    temp = err.file;
                    std::thread::sleep(std::time::Duration::from_millis(5 << attempt));
                    attempt += 1;
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("Failed to write config to {}", path.display()))
                }
            }
        }
    }
}

/// Boxed future returned by [`ConfigPersistence`].
pub type PersistFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = std::result::Result<(), String>> + Send>>;

/// Abstraction for the single-writer config/vault persistence service so integration crates
/// can persist updates without bypassing `ConfigSaver` ordering.
pub trait ConfigPersistence: Send + Sync {
    fn save_now_with_vault(&self, snapshot: AppConfig) -> PersistFuture;
}

fn quarantine_corrupt_config(path: &Path) -> Option<PathBuf> {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("config");
    let quarantined = path.with_file_name(format!("{stem}.corrupt.{ts}.json"));
    if std::fs::rename(path, &quarantined).is_ok() {
        return Some(quarantined);
    }
    if std::fs::copy(path, &quarantined).is_ok() {
        return Some(quarantined);
    }
    None
}

#[test]
fn adaptive_mix_limits() {
    let cfg: AppConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(cfg.beats(), 8);
    assert_eq!(AppConfig::mix_duration(4, 120.), Some(2.));
    assert_eq!(AppConfig::mix_duration(8, 120.), Some(4.));
    assert_eq!(AppConfig::mix_duration(16, 70.), Some(12.));
    assert_eq!(AppConfig::mix_duration(8, f32::NAN), None);
}

#[test]
fn invalid_mix_beats_falls_back_to_8() {
    let mut cfg: AppConfig = serde_json::from_str("{}").unwrap();
    assert_eq!(cfg.beats(), 8);

    for valid in [4, 8, 16] {
        cfg.mix_beats = Some(valid);
        assert_eq!(cfg.beats(), valid);
    }

    for invalid in [0, 1, 2, 12, 255] {
        cfg.mix_beats = Some(invalid);
        assert_eq!(cfg.beats(), 8);
    }
}

#[test]
fn corrupt_config_is_quarantined_and_falls_back_safely() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");
    std::fs::write(&cfg_path, "{ invalid json truncated...").unwrap();

    let outcome = AppConfig::load_from_path_with_recovery(&cfg_path);
    assert!(outcome.warning.is_some());
    let q_path = outcome.quarantined_path.expect("expected quarantined copy");
    assert!(q_path.exists());
    assert_eq!(
        std::fs::read_to_string(&q_path).unwrap(),
        "{ invalid json truncated..."
    );
    assert_eq!(
        outcome.config.state.volume,
        AppConfig::default().state.volume
    );
}

#[test]
fn corrupt_config_recovers_from_backup_when_available() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");

    let mut first = AppConfig::default();
    first.state.volume = 42;
    first.save_to_path(&cfg_path).unwrap();

    let mut second = first.clone();
    second.state.volume = 77;
    second.save_to_path(&cfg_path).unwrap();

    // Corrupt primary config.json; backup should still contain volume = 42.
    std::fs::write(&cfg_path, "{bad").unwrap();

    let outcome = AppConfig::load_from_path_with_recovery(&cfg_path);
    assert!(outcome.warning.is_some());
    assert!(outcome.quarantined_path.is_some());
    assert_eq!(outcome.config.state.volume, 42);
}

#[test]
fn config_loader_forward_compat_unknown_fields_and_corrupt_corpus() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_path = dir.path().join("config.json");

    // Forward-compatibility: unknown future fields should be ignored cleanly.
    std::fs::write(
        &cfg_path,
        r#"{"state":{"volume":63},"futureFeature":{"nested":[1,2,3]}}"#,
    )
    .unwrap();
    let outcome = AppConfig::load_from_path_with_recovery(&cfg_path);
    assert!(outcome.warning.is_none());
    assert_eq!(outcome.config.state.volume, 63);

    // Corrupt corpus must never panic.
    for bad in [
        "{truncated",
        "\0\0\0",
        "[1,2,3]",
        "\"str\"",
        "{\"state\":\"wrong\"}",
    ] {
        let bad_path = dir.path().join("bad.json");
        std::fs::write(&bad_path, bad).unwrap();
        let res = AppConfig::load_from_path_with_recovery(&bad_path);
        assert!(res.warning.is_some(), "expected warning for {bad:?}");
    }
}
