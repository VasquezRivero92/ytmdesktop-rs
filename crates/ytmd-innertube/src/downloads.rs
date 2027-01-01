use anyhow::{Context, Result};
use futures_util::StreamExt;
use reqwest::header::USER_AGENT;
use reqwest::Client;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tokio::io::AsyncWriteExt;
use tracing::{info, warn};
use ytmd_core::{DownloadedTrack, PlayerQueueItem};

pub const MAX_DOWNLOAD_BYTES: u64 = 250 * 1024 * 1024;

static INDEX_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static IN_FLIGHT_DOWNLOADS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

fn index_lock() -> &'static Mutex<()> {
    INDEX_LOCK.get_or_init(|| Mutex::new(()))
}

fn in_flight_set() -> &'static Mutex<HashSet<String>> {
    IN_FLIGHT_DOWNLOADS.get_or_init(|| Mutex::new(HashSet::new()))
}

struct InFlightDownloadGuard {
    video_id: String,
}

impl InFlightDownloadGuard {
    fn acquire(video_id: &str) -> Result<Self> {
        let mut set = in_flight_set().lock().unwrap_or_else(|e| e.into_inner());
        if !set.insert(video_id.to_string()) {
            anyhow::bail!("Download already in progress for {video_id}");
        }
        Ok(Self {
            video_id: video_id.to_string(),
        })
    }
}

impl Drop for InFlightDownloadGuard {
    fn drop(&mut self) {
        let mut set = in_flight_set().lock().unwrap_or_else(|e| e.into_inner());
        set.remove(&self.video_id);
    }
}

pub struct DownloadManager {
    dir: PathBuf,
}

impl DownloadManager {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    fn index_path(&self) -> PathBuf {
        self.dir.join("downloads_index.json")
    }

    fn index_backup_path(&self) -> PathBuf {
        self.dir.join("downloads_index.json.bak")
    }

    pub fn list(&self) -> Vec<DownloadedTrack> {
        let _guard = index_lock().lock().unwrap_or_else(|e| e.into_inner());
        self.load_index_locked()
    }

    fn load_index_locked(&self) -> Vec<DownloadedTrack> {
        let path = self.index_path();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<Vec<DownloadedTrack>>(&raw) {
                Ok(mut tracks) => {
                    tracks.retain(|t| Path::new(&t.file_path).exists());
                    return tracks;
                }
                Err(e) => {
                    let ts = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let quarantined = self.dir.join(format!("downloads_index.corrupt.{ts}.json"));
                    let _ = std::fs::rename(&path, &quarantined);
                    warn!(error = %e, "Corrupt downloads_index.json quarantined");
                }
            }
        }

        let backup = self.index_backup_path();
        if let Ok(raw_bak) = std::fs::read_to_string(&backup) {
            if let Ok(mut tracks) = serde_json::from_str::<Vec<DownloadedTrack>>(&raw_bak) {
                tracks.retain(|t| Path::new(&t.file_path).exists());
                let _ = std::fs::rename(&backup, &path);
                warn!("Recovered downloads_index.json from backup");
                return tracks;
            }
        }
        Vec::new()
    }

    pub fn local_path(&self, video_id: &str) -> Option<PathBuf> {
        self.list()
            .into_iter()
            .find(|t| t.video_id == video_id)
            .map(|t| PathBuf::from(t.file_path))
            .filter(|p| p.exists())
    }

    fn save_index_locked(&self, tracks: &[DownloadedTrack]) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(tracks)?;
        let nonce: u64 = rand::random();
        let temp_path = self.dir.join(format!(
            "downloads_index.{}.{nonce:016x}.tmp",
            std::process::id()
        ));
        {
            let mut f = std::fs::File::create(&temp_path)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
        }

        let target = self.index_path();
        let backup = self.index_backup_path();
        let had_target = target.exists();
        if had_target {
            let _ = std::fs::remove_file(&backup);
            if let Err(e) = std::fs::rename(&target, &backup) {
                let _ = std::fs::remove_file(&temp_path);
                return Err(e).context("Failed staging previous downloads index");
            }
        }

        match std::fs::rename(&temp_path, &target) {
            Ok(()) => {
                if had_target {
                    let _ = std::fs::remove_file(&backup);
                }
                Ok(())
            }
            Err(e) => {
                if had_target {
                    let _ = std::fs::rename(&backup, &target);
                }
                let _ = std::fs::remove_file(&temp_path);
                Err(e).context("Failed committing downloads index")
            }
        }
    }

    fn upsert_index(&self, track: DownloadedTrack) -> Result<()> {
        let _guard = index_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.load_index_locked();
        list.retain(|t| t.video_id != track.video_id);
        list.insert(0, track);
        self.save_index_locked(&list)
    }

    pub fn reconcile_orphans(&self) -> usize {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut removed = 0usize;
        for entry in entries.flatten() {
            let path = entry.path();
            let is_part = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext == "part");
            if is_part && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn download_stream(
        &self,
        http: &Client,
        video_id: &str,
        title: &str,
        author: &str,
        album: Option<String>,
        duration_seconds: u64,
        thumbnail_url: Option<String>,
        stream_url: &str,
        mime_type: &str,
        user_agent: &str,
    ) -> Result<DownloadedTrack> {
        let _in_flight = InFlightDownloadGuard::acquire(video_id)?;
        std::fs::create_dir_all(&self.dir)?;

        let ext = if mime_type.contains("webm") {
            "webm"
        } else if mime_type.contains("ogg") || mime_type.contains("opus") {
            "opus"
        } else {
            "m4a"
        };

        let safe_name = sanitize_filename(&format!("{author} - {title} [{video_id}]"));
        let dest = self.dir.join(format!("{safe_name}.{ext}"));
        let nonce: u64 = rand::random();
        let temp_dest = self.dir.join(format!(
            "{safe_name}.{ext}.{}.{nonce:016x}.part",
            std::process::id()
        ));

        let resp = http
            .get(stream_url)
            .header(USER_AGENT, user_agent)
            .send()
            .await
            .context("Failed to download audio stream")?;

        if !resp.status().is_success() {
            anyhow::bail!("Download returned HTTP {}", resp.status());
        }

        let mut file = tokio::fs::File::create(&temp_dest)
            .await
            .with_context(|| format!("Failed creating {}", temp_dest.display()))?;
        let mut total_bytes: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            match chunk_res {
                Ok(chunk) => {
                    if let Err(e) = file.write_all(&chunk).await {
                        let _ = tokio::fs::remove_file(&temp_dest).await;
                        return Err(e)
                            .with_context(|| format!("Failed writing {}", temp_dest.display()));
                    }
                    total_bytes = total_bytes.saturating_add(chunk.len() as u64);
                    if total_bytes > MAX_DOWNLOAD_BYTES {
                        drop(file);
                        let _ = tokio::fs::remove_file(&temp_dest).await;
                        anyhow::bail!("Download exceeded size limit ({MAX_DOWNLOAD_BYTES} bytes)");
                    }
                }
                Err(e) => {
                    let _ = tokio::fs::remove_file(&temp_dest).await;
                    return Err(e).context("Failed reading audio stream chunk");
                }
            }
        }
        file.flush()
            .await
            .context("Failed flushing downloaded audio")?;
        file.sync_all()
            .await
            .context("Failed syncing downloaded audio")?;
        drop(file);

        let backup_dest = self.dir.join(format!(
            "{safe_name}.{ext}.{}.{nonce:016x}.bak",
            std::process::id()
        ));
        let had_dest = dest.exists();
        if had_dest {
            if let Err(e) = tokio::fs::rename(&dest, &backup_dest).await {
                let _ = tokio::fs::remove_file(&temp_dest).await;
                return Err(e).with_context(|| format!("Failed staging {}", dest.display()));
            }
        }

        if let Err(e) = tokio::fs::rename(&temp_dest, &dest).await {
            if had_dest {
                let _ = tokio::fs::rename(&backup_dest, &dest).await;
            }
            let _ = tokio::fs::remove_file(&temp_dest).await;
            return Err(e).with_context(|| format!("Failed finalizing {}", dest.display()));
        }
        if had_dest {
            let _ = tokio::fs::remove_file(&backup_dest).await;
        }

        let track = DownloadedTrack {
            video_id: video_id.to_string(),
            title: title.to_string(),
            author: author.to_string(),
            album,
            duration_seconds,
            thumbnail_url,
            file_path: dest.to_string_lossy().to_string(),
            file_size_bytes: total_bytes,
            downloaded_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64,
        };

        self.upsert_index(track.clone())?;

        info!("Downloaded offline track '{}' to {}", title, dest.display());
        Ok(track)
    }

    pub fn delete(&self, video_id: &str) -> Result<Vec<DownloadedTrack>> {
        let _guard = index_lock().lock().unwrap_or_else(|e| e.into_inner());
        let mut list = self.load_index_locked();
        if let Some(pos) = list.iter().position(|t| t.video_id == video_id) {
            let removed = list.remove(pos);
            let _ = std::fs::remove_file(&removed.file_path);
        }
        self.save_index_locked(&list)?;
        Ok(list)
    }
}

pub fn export_playlist_m3u(title: &str, tracks: &[PlayerQueueItem], path: &Path) -> Result<()> {
    let mut out = format!("#EXTM3U\n#PLAYLIST:{title}\n");
    for t in tracks {
        out.push_str(&format!(
            "#EXTINF:{},{} - {}\nhttps://music.youtube.com/watch?v={}\n",
            t.duration_seconds, t.author, t.title, t.video_id
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, out)?;
    Ok(())
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            other => other,
        })
        .collect();
    cleaned.trim().chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_filename_strips_invalid_chars() {
        assert_eq!(
            sanitize_filename("Artist: Song? <Live> / 2026*"),
            "Artist_ Song_ _Live_ _ 2026_"
        );
    }

    #[test]
    fn export_m3u_writes_valid_playlist() {
        let dir = std::env::temp_dir().join(format!("ytmd_test_m3u_{}", std::process::id()));
        let path = dir.join("mix.m3u");
        let tracks = vec![PlayerQueueItem {
            thumbnails: Vec::new(),
            title: "Song A".to_string(),
            author: "Artist A".to_string(),
            duration: "3:20".to_string(),
            duration_seconds: 200,
            selected: false,
            video_id: "abc12345678".to_string(),
            album: None,
            album_id: None,
            channel_id: None,
            counterparts: None,
        }];
        export_playlist_m3u("My Mix", &tracks, &path).unwrap();
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("#EXTM3U"));
        assert!(content.contains("#PLAYLIST:My Mix"));
        assert!(content.contains("#EXTINF:200,Artist A - Song A"));
        assert!(content.contains("https://music.youtube.com/watch?v=abc12345678"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_index_updates_do_not_lose_entries() {
        let dir = std::env::temp_dir().join(format!(
            "ytmd_test_dl_idx_{}_{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let mut handles = Vec::new();
        for i in 0..20 {
            let dir_c = dir.clone();
            handles.push(std::thread::spawn(move || {
                let file_path = dir_c.join(format!("track_{i}.m4a"));
                std::fs::write(&file_path, b"audio").unwrap();
                let dm = DownloadManager::new(dir_c);
                dm.upsert_index(DownloadedTrack {
                    video_id: format!("vid_{i}"),
                    title: format!("Song {i}"),
                    author: "Artist".to_string(),
                    album: None,
                    duration_seconds: 120,
                    thumbnail_url: None,
                    file_path: file_path.to_string_lossy().to_string(),
                    file_size_bytes: 5,
                    downloaded_at: i,
                })
                .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let dm = DownloadManager::new(dir.clone());
        let listed = dm.list();
        assert_eq!(listed.len(), 20);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_download_preserves_existing_file_and_cleans_part() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!(
            "ytmd_test_dl_fail_{}_{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let existing_path = dir.join("Artist - Song [vid_keep].m4a");
        std::fs::write(&existing_path, b"original_good_bytes").unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let _ = sock
                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        });

        let dm = DownloadManager::new(dir.clone());
        let http = Client::new();
        let err = dm
            .download_stream(
                &http,
                "vid_keep",
                "Song",
                "Artist",
                None,
                100,
                None,
                &format!("http://{addr}/stream"),
                "audio/mp4",
                "test",
            )
            .await;
        assert!(err.is_err());
        assert_eq!(
            std::fs::read(&existing_path).unwrap(),
            b"original_good_bytes"
        );
        assert_eq!(dm.reconcile_orphans(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_index_recovers_from_backup_after_crash_between_renames() {
        let dir = std::env::temp_dir().join(format!(
            "ytmd_test_dl_bak_{}_{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("track_bak.m4a");
        std::fs::write(&file_path, b"audio_data").unwrap();

        let dm = DownloadManager::new(dir.clone());
        let tracks = vec![DownloadedTrack {
            video_id: "vid_bak".to_string(),
            title: "Recovered".to_string(),
            author: "Artist".to_string(),
            album: None,
            duration_seconds: 120,
            thumbnail_url: None,
            file_path: file_path.to_string_lossy().to_string(),
            file_size_bytes: 10,
            downloaded_at: 1,
        }];
        std::fs::write(
            dm.index_backup_path(),
            serde_json::to_string_pretty(&tracks).unwrap(),
        )
        .unwrap();

        let listed = dm.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].video_id, "vid_bak");
        assert!(dm.index_path().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_flight_guard_deduplicates_concurrent_video_id() {
        let g1 = InFlightDownloadGuard::acquire("vid_dup_test").unwrap();
        assert!(InFlightDownloadGuard::acquire("vid_dup_test").is_err());
        let g2 = InFlightDownloadGuard::acquire("vid_other_test").unwrap();
        drop(g1);
        let g3 = InFlightDownloadGuard::acquire("vid_dup_test").unwrap();
        drop(g2);
        drop(g3);
    }

    #[test]
    fn reconcile_orphans_removes_only_part_files_preserving_other_files() {
        let dir = std::env::temp_dir().join(format!(
            "ytmd_test_dl_part_{}_{:x}",
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let part_file = dir.join("temp.m4a.123.part");
        let audio_file = dir.join("good.m4a");
        let note_file = dir.join("notes.txt");
        std::fs::write(&part_file, b"partial").unwrap();
        std::fs::write(&audio_file, b"good").unwrap();
        std::fs::write(&note_file, b"keep").unwrap();

        let dm = DownloadManager::new(dir.clone());
        assert_eq!(dm.reconcile_orphans(), 1);
        assert!(!part_file.exists());
        assert!(audio_file.exists());
        assert!(note_file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
