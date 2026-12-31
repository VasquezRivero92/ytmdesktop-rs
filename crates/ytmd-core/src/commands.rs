use crate::models::{
    AccountInfo, AlbumOrPlaylistDetail, DownloadedTrack, LibraryData, LikeStatus, OAuthTokens,
    PlayerQueueItem, PlayerState, RepeatMode, SearchFilter, SearchResultItem, ShelfSection,
    SponsorSegment, SyncedLyrics, VideoDetails,
};
use std::fmt;
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerCommandSendError {
    Full,
    Closed,
}

impl fmt::Display for PlayerCommandSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Full => write!(f, "Player command queue is full"),
            Self::Closed => write!(f, "Player command channel is closed"),
        }
    }
}

impl std::error::Error for PlayerCommandSendError {}

impl PlayerCommand {
    pub fn is_critical(&self) -> bool {
        matches!(
            self,
            Self::Play
                | Self::Pause
                | Self::PlayPause
                | Self::Stop
                | Self::Mute
                | Self::Unmute
                | Self::ToggleMute
                | Self::SetOutputDevice(_)
                | Self::Logout
        )
    }
}

#[derive(Clone, Debug)]
pub struct PlayerCommandSender {
    normal_tx: mpsc::Sender<PlayerCommand>,
    critical_tx: mpsc::Sender<PlayerCommand>,
}

impl PlayerCommandSender {
    pub fn send(&self, cmd: PlayerCommand) -> Result<(), PlayerCommandSendError> {
        let tx = if cmd.is_critical() {
            &self.critical_tx
        } else {
            &self.normal_tx
        };
        tx.try_send(cmd).map_err(|err| match err {
            mpsc::error::TrySendError::Full(_) => PlayerCommandSendError::Full,
            mpsc::error::TrySendError::Closed(_) => PlayerCommandSendError::Closed,
        })
    }
}

pub struct PlayerCommandReceiver {
    normal_rx: mpsc::Receiver<PlayerCommand>,
    critical_rx: mpsc::Receiver<PlayerCommand>,
    consecutive_critical: u8,
}

impl PlayerCommandReceiver {
    const CRITICAL_BURST_LIMIT: u8 = 8;

    pub async fn recv(&mut self) -> Option<PlayerCommand> {
        if self.consecutive_critical >= Self::CRITICAL_BURST_LIMIT {
            if let Ok(cmd) = self.normal_rx.try_recv() {
                self.consecutive_critical = 0;
                return Some(cmd);
            }
        }

        tokio::select! {
            biased;
            maybe_crit = self.critical_rx.recv() => {
                match maybe_crit {
                    Some(cmd) => {
                        self.consecutive_critical = self.consecutive_critical.saturating_add(1);
                        Some(cmd)
                    }
                    None => {
                        let res = self.normal_rx.recv().await;
                        if res.is_some() {
                            self.consecutive_critical = 0;
                        }
                        res
                    }
                }
            }
            maybe_norm = self.normal_rx.recv() => {
                match maybe_norm {
                    Some(cmd) => {
                        self.consecutive_critical = 0;
                        Some(cmd)
                    }
                    None => {
                        let res = self.critical_rx.recv().await;
                        if res.is_some() {
                            self.consecutive_critical = self.consecutive_critical.saturating_add(1);
                        }
                        res
                    }
                }
            }
        }
    }

    pub fn try_recv(&mut self) -> Result<PlayerCommand, mpsc::error::TryRecvError> {
        if self.consecutive_critical >= Self::CRITICAL_BURST_LIMIT {
            if let Ok(cmd) = self.normal_rx.try_recv() {
                self.consecutive_critical = 0;
                return Ok(cmd);
            }
        }
        match self.critical_rx.try_recv() {
            Ok(cmd) => {
                self.consecutive_critical = self.consecutive_critical.saturating_add(1);
                Ok(cmd)
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                let cmd = self.normal_rx.try_recv()?;
                self.consecutive_critical = 0;
                Ok(cmd)
            }
            Err(mpsc::error::TryRecvError::Disconnected) => {
                let cmd = self.normal_rx.try_recv()?;
                self.consecutive_critical = 0;
                Ok(cmd)
            }
        }
    }
}

pub fn player_command_channel(
    normal_capacity: usize,
    critical_capacity: usize,
) -> (PlayerCommandSender, PlayerCommandReceiver) {
    let (normal_tx, normal_rx) = mpsc::channel(normal_capacity.max(1));
    let (critical_tx, critical_rx) = mpsc::channel(critical_capacity.max(1));
    (
        PlayerCommandSender {
            normal_tx,
            critical_tx,
        },
        PlayerCommandReceiver {
            normal_rx,
            critical_rx,
            consecutive_critical: 0,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saturated_normal_queue_still_delivers_critical_commands_and_avoids_starvation() {
        let (tx, mut rx) = player_command_channel(4, 16);

        for i in 0..4 {
            assert_eq!(tx.send(PlayerCommand::SetVolume(i as u8)), Ok(()));
        }
        assert_eq!(
            tx.send(PlayerCommand::SetVolume(99)),
            Err(PlayerCommandSendError::Full)
        );

        assert_eq!(tx.send(PlayerCommand::Mute), Ok(()));
        assert_eq!(tx.send(PlayerCommand::Pause), Ok(()));
        assert_eq!(tx.send(PlayerCommand::Stop), Ok(()));

        // Critical commands are delivered ahead of queued normal commands.
        assert!(matches!(rx.try_recv(), Ok(PlayerCommand::Mute)));
        assert!(matches!(rx.try_recv(), Ok(PlayerCommand::Pause)));
        assert!(matches!(rx.try_recv(), Ok(PlayerCommand::Stop)));

        // Fairness: after CRITICAL_BURST_LIMIT consecutive critical commands (3 already received + 5 more = 8),
        // a queued normal command runs so normal commands cannot starve.
        for _ in 0..(PlayerCommandReceiver::CRITICAL_BURST_LIMIT - 3) {
            assert_eq!(tx.send(PlayerCommand::Play), Ok(()));
            assert!(matches!(rx.try_recv(), Ok(PlayerCommand::Play)));
        }
        assert_eq!(tx.send(PlayerCommand::Play), Ok(()));
        assert!(matches!(rx.try_recv(), Ok(PlayerCommand::SetVolume(0))));

        drop(rx);
        assert_eq!(
            tx.send(PlayerCommand::Stop),
            Err(PlayerCommandSendError::Closed)
        );
    }
}
