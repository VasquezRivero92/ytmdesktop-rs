use anyhow::{Context, Result};
use futures_util::StreamExt;
use reqwest::header::USER_AGENT;
use reqwest::Client;
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use tracing::info;
use ytmd_core::{DownloadedTrack, PlayerQueueItem};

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

    pub fn list(&self) -> Vec<DownloadedTrack> {
        let raw = match std::fs::read_to_string(self.index_path()) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let mut tracks: Vec<DownloadedTrack> = serde_json::from_str(&raw).unwrap_or_default();
        tracks.retain(|t| Path::new(&t.file_path).exists());
        tracks
    }

    pub fn local_path(&self, video_id: &str) -> Option<PathBuf> {
        self.list()
            .into_iter()
            .find(|t| t.video_id == video_id)
            .map(|t| PathBuf::from(t.file_path))
            .filter(|p| p.exists())
    }

    fn save_index(&self, tracks: &[DownloadedTrack]) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let json = serde_json::to_string_pretty(tracks)?;
        std::fs::write(self.index_path(), json)?;
        Ok(())
    }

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
        let temp_dest = self.dir.join(format!("{safe_name}.{ext}.part"));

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
        drop(file);

        if dest.exists() {
            let _ = tokio::fs::remove_file(&dest).await;
        }
        tokio::fs::rename(&temp_dest, &dest)
            .await
            .with_context(|| format!("Failed finalizing {}", dest.display()))?;

        let track = DownloadedTrack {
            video_id: video_id.to_string(),
            title: title.to_string(),
            author: author.to_string(),
            album,
            duration_seconds,
            thumbnail_url,
            file_path: dest.to_string_lossy().to_string(),
            file_size_bytes: total_bytes,
            downloaded_at: chrono::Utc::now().timestamp(),
        };

        let mut list = self.list();
        list.retain(|t| t.video_id != video_id);
        list.insert(0, track.clone());
        self.save_index(&list)?;

        info!("Downloaded offline track '{}' to {}", title, dest.display());
        Ok(track)
    }

    pub fn delete(&self, video_id: &str) -> Result<Vec<DownloadedTrack>> {
        let mut list = self.list();
        if let Some(pos) = list.iter().position(|t| t.video_id == video_id) {
            let removed = list.remove(pos);
            let _ = std::fs::remove_file(&removed.file_path);
        }
        self.save_index(&list)?;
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
}
