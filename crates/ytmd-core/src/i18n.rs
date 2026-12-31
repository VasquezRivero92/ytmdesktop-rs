use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AppLanguage {
    #[default]
    Es,
    En,
}

impl AppLanguage {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Es => "Español",
            Self::En => "English",
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Es => "es",
            Self::En => "en",
        }
    }

    pub fn all() -> &'static [AppLanguage] {
        &[Self::Es, Self::En]
    }
}

pub struct UiStrings {
    pub nav_home: &'static str,
    pub nav_explore: &'static str,
    pub nav_library: &'static str,
    pub nav_search: &'static str,
    pub nav_downloads: &'static str,
    pub nav_now_playing: &'static str,
    pub nav_queue: &'static str,
    pub nav_lyrics: &'static str,
    pub nav_equalizer: &'static str,
    pub nav_settings: &'static str,
    pub search_placeholder: &'static str,
    pub search_button: &'static str,
    pub library_playlists: &'static str,
    pub library_liked: &'static str,
    pub library_history: &'static str,
    pub library_downloads: &'static str,
    pub no_active_playback: &'static str,
    pub settings_title: &'static str,
    pub tab_general: &'static str,
    pub tab_appearance: &'static str,
    pub tab_playback: &'static str,
    pub tab_equalizer: &'static str,
    pub tab_integrations: &'static str,
    pub tab_shortcuts: &'static str,
    pub tab_network: &'static str,
    pub tab_account: &'static str,
    pub tab_about: &'static str,
    pub queue_title: &'static str,
    pub queue_filter_placeholder: &'static str,
    pub lyrics_title: &'static str,
    pub lyrics_synced_badge: &'static str,
    pub lyrics_plain_badge: &'static str,
    pub lyrics_empty: &'static str,
    pub downloads_title: &'static str,
    pub downloads_empty: &'static str,
    pub download_btn: &'static str,
    pub downloaded_badge: &'static str,
    pub sleep_timer: &'static str,
    pub ab_repeat: &'static str,
    pub sponsorblock_skipped: &'static str,
}

pub fn strings(lang: AppLanguage) -> UiStrings {
    match lang {
        AppLanguage::Es => UiStrings {
            nav_home: "Inicio",
            nav_explore: "Explorar",
            nav_library: "Biblioteca",
            nav_search: "Buscar",
            nav_downloads: "Descargas",
            nav_now_playing: "Reproduciendo",
            nav_queue: "Cola",
            nav_lyrics: "Letras",
            nav_equalizer: "Ecualizador",
            nav_settings: "Configuración",
            search_placeholder: "Buscar canciones, álbumes, artistas...",
            search_button: "Buscar",
            library_playlists: "Playlists",
            library_liked: "Me gusta",
            library_history: "Historial",
            library_downloads: "Descargas",
            no_active_playback: "Sin reproducción activa",
            settings_title: "Configuración",
            tab_general: "General",
            tab_appearance: "Apariencia",
            tab_playback: "Audio y Reproducción",
            tab_equalizer: "Ecualizador",
            tab_integrations: "Integraciones",
            tab_shortcuts: "Atajos",
            tab_network: "Red",
            tab_account: "Cuenta YTM",
            tab_about: "Acerca de",
            queue_title: "A continuación",
            queue_filter_placeholder: "Filtrar en la cola...",
            lyrics_title: "Letras",
            lyrics_synced_badge: "Sincronizada",
            lyrics_plain_badge: "Texto",
            lyrics_empty: "No hay letras disponibles para esta canción.",
            downloads_title: "Descargas Offline",
            downloads_empty:
                "Aún no has descargado canciones. Usa el botón Descargar en cualquier pista.",
            download_btn: "Descargar",
            downloaded_badge: "Offline",
            sleep_timer: "Temporizador",
            ab_repeat: "Bucle A-B",
            sponsorblock_skipped: "Segmento saltado por SponsorBlock",
        },
        AppLanguage::En => UiStrings {
            nav_home: "Home",
            nav_explore: "Explore",
            nav_library: "Library",
            nav_search: "Search",
            nav_downloads: "Downloads",
            nav_now_playing: "Now Playing",
            nav_queue: "Queue",
            nav_lyrics: "Lyrics",
            nav_equalizer: "Equalizer",
            nav_settings: "Settings",
            search_placeholder: "Search songs, albums, artists...",
            search_button: "Search",
            library_playlists: "Playlists",
            library_liked: "Liked Songs",
            library_history: "History",
            library_downloads: "Downloads",
            no_active_playback: "Nothing playing",
            settings_title: "Settings",
            tab_general: "General",
            tab_appearance: "Appearance",
            tab_playback: "Audio & Playback",
            tab_equalizer: "Equalizer",
            tab_integrations: "Integrations",
            tab_shortcuts: "Shortcuts",
            tab_network: "Network",
            tab_account: "YTM Account",
            tab_about: "About",
            queue_title: "Up Next",
            queue_filter_placeholder: "Filter queue...",
            lyrics_title: "Lyrics",
            lyrics_synced_badge: "Synced",
            lyrics_plain_badge: "Plain",
            lyrics_empty: "No lyrics available for this track.",
            downloads_title: "Offline Downloads",
            downloads_empty:
                "No downloaded tracks yet. Click Download on any track to save it offline.",
            download_btn: "Download",
            downloaded_badge: "Offline",
            sleep_timer: "Sleep Timer",
            ab_repeat: "A-B Loop",
            sponsorblock_skipped: "Segment skipped by SponsorBlock",
        },
    }
}
