use crate::models::{
    AccountInfo, AlbumOrPlaylistDetail, DownloadedTrack, LibraryData, LikeStatus, OAuthTokens,
    PlayerQueueItem, PlayerState, RepeatMode, SearchFilter, SearchResultItem, ShelfSection,
    SponsorSegment, SyncedLyrics, VideoDetails,
};
use std::path::PathBuf;
use tokio::sync::oneshot;

#[derive(Debug)]
pub struct PendingAuthRequest {
    pub request_id: String,
    pub app_id: String,
    pub app_name: String,
    pub code: String,
    pub respond_to: oneshot::Sender<bool>,
}

#[derive(Debug)]
pub enum PlayerCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekTo(f64),
    SetVolume(u8),
    VolumeUp,
    VolumeDown,
    Mute,
    Unmute,
    ToggleMute,
    SetRepeatMode(RepeatMode),
    CycleRepeat,
    ToggleShuffle,
    PlayVideo {
        video_id: String,
        playlist_id: Option<String>,
    },
    PlayQueueIndex(usize),
    PlaySelection(Vec<PlayerQueueItem>),
    PlayTrackList {
        items: Vec<PlayerQueueItem>,
        start_index: usize,
        playlist_id: Option<String>,
    },
    QueueAdd {
        video_id: Option<String>,
        playlist_id: Option<String>,
        index: usize,
    },
    QueueRemove(usize),
    QueueMove {
        from_index: usize,
        to_index: usize,
    },
    ToggleLike,
    ToggleDislike,
    SetLikeStatus(LikeStatus),
    Search {
        query: String,
        filter: SearchFilter,
        respond_to: oneshot::Sender<Result<Vec<SearchResultItem>, String>>,
    },
    LoadHome {
        respond_to: oneshot::Sender<Result<Vec<ShelfSection>, String>>,
    },
    LoadExplore {
        respond_to: oneshot::Sender<Result<Vec<ShelfSection>, String>>,
    },
    LoadBrowse {
        browse_id: String,
        respond_to: oneshot::Sender<Result<AlbumOrPlaylistDetail, String>>,
    },
    LoadLibraryPlaylists {
        respond_to: oneshot::Sender<Result<Vec<ShelfSection>, String>>,
    },
    LoadLibraryFull {
        respond_to: oneshot::Sender<Result<LibraryData, String>>,
    },
    LoadAccountInfo {
        respond_to: oneshot::Sender<Result<Option<AccountInfo>, String>>,
    },
    VerifyAndImportAccount {
        cookie: String,
        respond_to: oneshot::Sender<Result<(AccountInfo, LibraryData), String>>,
    },
    StartBrowserLogin {
        respond_to: oneshot::Sender<Result<(AccountInfo, LibraryData), String>>,
    },
    StartOAuthWebLogin {
        client_id: String,
        client_secret: String,
        respond_to: oneshot::Sender<Result<(AccountInfo, LibraryData, OAuthTokens), String>>,
    },
    Logout,
    LoadLyrics {
        browse_id: String,
        respond_to: oneshot::Sender<Result<Option<String>, String>>,
    },
    ResolveVideoStream {
        video_id: String,
        respond_to: oneshot::Sender<Result<(String, String), String>>,
    },
    UpdateCookie(Option<String>),
    ApplyPreferences(Box<crate::AppConfig>),
    ReloadConfig,
    SetPlaybackSpeed(f32),
    SetEqualizer {
        enabled: bool,
        bands_db: [f32; 10],
    },
    SetNormalizeVolume(bool),
    SetOutputDevice(Option<String>),
    SetSleepTimer(Option<u64>),
    SetAbRepeat {
        a_secs: Option<f64>,
        b_secs: Option<f64>,
    },
    DownloadTrack {
        video_id: String,
        title: String,
        author: String,
        album: Option<String>,
        duration_seconds: u64,
        thumbnail_url: Option<String>,
    },
    DeleteDownload(String),
    ExportPlaylistM3u {
        title: String,
        tracks: Vec<PlayerQueueItem>,
        path: PathBuf,
    },
    SetLyricsOffset {
        video_id: String,
        offset_ms: i64,
    },
    LoadDownloads,
}

#[derive(Debug, Clone)]
pub struct UiNotification {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    StateChanged(PlayerState),
    NewPlayback(VideoDetails),
    TrackEnded,
    CompanionAuthPrompt {
        request_id: String,
        app_id: String,
        app_name: String,
        code: String,
    },
    LyricsAvailable(Option<String>),
    SyncedLyricsAvailable(Option<SyncedLyrics>),
    SponsorSegmentsLoaded(Vec<SponsorSegment>),
    SleepTimerRemaining(Option<u64>),
    DownloadsUpdated(Vec<DownloadedTrack>),
    Toast(String),
    Error(String),
}
