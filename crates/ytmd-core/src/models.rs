use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! int_enum {
    ($name:ident, $default:ident, $( $variant:ident = $val:expr ),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(i32)]
        pub enum $name {
            $( $variant = $val, )+
        }

        impl Default for $name {
            fn default() -> Self {
                Self::$default
            }
        }

        impl From<$name> for i32 {
            fn from(v: $name) -> Self {
                v as i32
            }
        }

        impl TryFrom<i32> for $name {
            type Error = String;
            fn try_from(value: i32) -> Result<Self, Self::Error> {
                match value {
                    $( $val => Ok(Self::$variant), )+
                    other => Err(format!("Invalid {} value: {}", stringify!($name), other)),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_i32(*self as i32)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let v = i32::deserialize(deserializer)?;
                Self::try_from(v).map_err(serde::de::Error::custom)
            }
        }
    };
}

int_enum!(
    VideoState,
    Unknown,
    Unknown = -1,
    Paused = 0,
    Playing = 1,
    Buffering = 2
);

int_enum!(RepeatMode, None, Unknown = -1, None = 0, All = 1, One = 2);

int_enum!(
    LikeStatus,
    Unknown,
    Unknown = -1,
    Dislike = 0,
    Indifferent = 1,
    Like = 2
);

int_enum!(
    VideoType,
    Unknown,
    Unknown = -1,
    MusicAudio = 0,
    MusicVideo = 1,
    MusicUploaded = 2,
    PodcastEpisode = 3
);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Thumbnail {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoDetails {
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub author: String,
    pub channel_id: String,
    pub duration_seconds: u64,
    pub thumbnails: Vec<Thumbnail>,
    pub title: String,
    pub id: String,
    pub like_status: LikeStatus,
    pub video_type: VideoType,
    pub is_live: bool,
}

impl VideoDetails {
    pub fn best_thumbnail_url(&self) -> Option<&str> {
        self.thumbnails
            .iter()
            .max_by_key(|t| t.width * t.height)
            .map(|t| t.url.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerQueueItem {
    pub thumbnails: Vec<Thumbnail>,
    pub title: String,
    pub author: String,
    pub duration: String,
    pub duration_seconds: u64,
    pub selected: bool,
    pub video_id: String,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub channel_id: Option<String>,
    pub counterparts: Option<Vec<PlayerQueueItem>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerQueue {
    pub automix_items: Vec<PlayerQueueItem>,
    pub autoplay: bool,
    pub is_generating: bool,
    pub is_infinite: bool,
    pub items: Vec<PlayerQueueItem>,
    pub repeat_mode: RepeatMode,
    pub selected_item_index: usize,
    pub shuffle_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub original_positions: Vec<usize>,
}

impl Default for PlayerQueue {
    fn default() -> Self {
        Self {
            automix_items: Vec::new(),
            autoplay: true,
            is_generating: false,
            is_infinite: false,
            items: Vec::new(),
            repeat_mode: RepeatMode::None,
            selected_item_index: 0,
            shuffle_enabled: false,
            original_positions: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub video_details: Option<VideoDetails>,
    pub playlist_id: Option<String>,
    pub track_state: VideoState,
    pub queue: Option<std::sync::Arc<PlayerQueue>>,
    pub video_progress: f64,
    pub volume: u8,
    pub muted: bool,
    pub ad_playing: bool,
    pub has_full_metadata: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_quality: Option<String>,
}

impl Default for PlayerState {
    fn default() -> Self {
        Self {
            video_details: None,
            playlist_id: None,
            track_state: VideoState::Unknown,
            queue: Some(Default::default()),
            video_progress: 0.0,
            volume: 80,
            muted: false,
            ad_playing: false,
            has_full_metadata: false,
            audio_quality: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchFilter {
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
}

impl SearchFilter {
    pub fn label(&self) -> &'static str {
        match self {
            Self::All => "Todo",
            Self::Songs => "Canciones",
            Self::Videos => "Videos",
            Self::Albums => "Álbumes",
            Self::Artists => "Artistas",
            Self::Playlists => "Playlists",
        }
    }

    pub fn innertube_params(&self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Songs => Some("EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"),
            Self::Videos => Some("EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D"),
            Self::Albums => Some("EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D"),
            Self::Artists => Some("EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D"),
            Self::Playlists => Some("EgWKAQIoAWoKEAkQChAFEAMQBA%3D%3D"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SearchResultKind {
    Song,
    Video,
    Album,
    Artist,
    Playlist,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultItem {
    pub kind: SearchResultKind,
    pub title: String,
    pub subtitle: String,
    pub video_id: Option<String>,
    pub browse_id: Option<String>,
    pub playlist_id: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub duration_seconds: Option<u64>,
    #[serde(default)]
    pub is_explicit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShelfItem {
    pub title: String,
    pub subtitle: String,
    pub video_id: Option<String>,
    pub browse_id: Option<String>,
    pub playlist_id: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShelfSection {
    pub title: String,
    pub items: Vec<ShelfItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumOrPlaylistDetail {
    pub browse_id: String,
    pub playlist_id: Option<String>,
    pub title: String,
    pub subtitle: String,
    pub description: Option<String>,
    pub thumbnails: Vec<Thumbnail>,
    pub tracks: Vec<PlayerQueueItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountInfo {
    pub name: String,
    pub handle: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryData {
    pub playlists: Vec<ShelfSection>,
    pub liked_songs: Vec<PlayerQueueItem>,
    pub history: Vec<PlayerQueueItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OAuthTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LyricLine {
    pub time_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
    pub plain: Option<String>,
    pub source: String,
    pub synced: bool,
}

impl SyncedLyrics {
    pub fn active_line_index(&self, position_secs: f64, offset_ms: i64) -> Option<usize> {
        if !self.synced || self.lines.is_empty() {
            return None;
        }
        let adjusted = position_secs + (offset_ms as f64 / 1000.0);
        let mut active = None;
        for (idx, line) in self.lines.iter().enumerate() {
            if line.time_secs <= adjusted + 0.05 {
                active = Some(idx);
            } else {
                break;
            }
        }
        active
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SponsorSegment {
    pub start_secs: f64,
    pub end_secs: f64,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DownloadedTrack {
    pub video_id: String,
    pub title: String,
    pub author: String,
    pub album: Option<String>,
    pub duration_seconds: u64,
    pub thumbnail_url: Option<String>,
    pub file_path: String,
    pub file_size_bytes: u64,
    pub downloaded_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AbRepeat {
    pub a_secs: Option<f64>,
    pub b_secs: Option<f64>,
}
