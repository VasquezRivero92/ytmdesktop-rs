use reqwest::Client;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;
use tracing::debug;
use ytmd_core::{AppConfig, LyricLine, SyncedLyrics};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibResponse {
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
    duration: Option<f64>,
}

fn cache_path(video_id: &str) -> PathBuf {
    let safe: String = video_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    AppConfig::data_dir()
        .join("lyrics_cache")
        .join(format!("{safe}.json"))
}

pub fn load_cached_lyrics(video_id: &str) -> Option<SyncedLyrics> {
    let path = cache_path(video_id);
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_cached_lyrics(video_id: &str, lyrics: &SyncedLyrics) {
    let path = cache_path(video_id);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(lyrics) {
        let _ = std::fs::write(path, json);
    }
}

pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
    let mut lines = Vec::new();
    for raw_line in lrc.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut rest = trimmed;
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            if let Some(end) = rest.find(']') {
                let tag = &rest[1..end];
                if let Some(secs) = parse_lrc_timestamp(tag) {
                    timestamps.push(secs);
                }
                rest = rest[end + 1..].trim_start();
            } else {
                break;
            }
        }
        let text = rest.trim().to_string();
        for ts in timestamps {
            lines.push(LyricLine {
                time_secs: ts,
                text: text.clone(),
            });
        }
    }
    lines.sort_by(|a, b| {
        a.time_secs
            .partial_cmp(&b.time_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    lines
}

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let (min_str, sec_str) = tag.split_once(':')?;
    let mins: f64 = min_str.trim().parse().ok()?;
    let secs: f64 = sec_str.trim().parse().ok()?;
    Some(mins * 60.0 + secs)
}

fn clean_artist(artist: &str) -> String {
    let mut s = artist.trim().to_string();
    for suffix in [
        " - Topic",
        " - topic",
        " VEVO",
        "VEVO",
        " Official",
        " Oficial",
    ] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim().to_string();
        }
    }
    // Use primary artist if multiple are separated by comma / ampersand / bullet
    for sep in [" • ", " · ", ", ", " & ", " x ", " X ", " feat. ", " ft. "] {
        if let Some((first, _)) = s.split_once(sep) {
            if !first.trim().is_empty() {
                s = first.trim().to_string();
            }
        }
    }
    s
}

fn clean_title(title: &str) -> String {
    let mut out = title.trim().to_string();
    // Strip pipe suffixes like "Song | Official Video"
    if let Some((left, _)) = out.split_once(" | ") {
        if !left.trim().is_empty() {
            out = left.trim().to_string();
        }
    }
    for marker in [
        "(Official Video)",
        "(Official Music Video)",
        "(Official Audio)",
        "(Official Lyric Video)",
        "(Lyric Video)",
        "(Video Oficial)",
        "(Vídeo Oficial)",
        "(Audio Oficial)",
        "(Letra)",
        "(Lyrics)",
        "(Visualizer)",
        "(Audio)",
        "(En Vivo)",
        "(Live)",
        "(Remastered",
        "(feat.",
        "(ft.",
        "[Official Video]",
        "[Official Music Video]",
        "[Official Audio]",
        "[Video Oficial]",
        "[Letra]",
        "[Lyrics]",
        "[Audio]",
    ] {
        if let Some(idx) = out.to_ascii_lowercase().find(&marker.to_ascii_lowercase()) {
            out.truncate(idx);
        }
    }
    out.trim().trim_end_matches('-').trim().to_string()
}

fn pick_best_lrclib_match(list: Vec<LrcLibResponse>, duration_secs: u64) -> Option<LrcLibResponse> {
    let target = duration_secs as f64;
    let mut synced_items: Vec<LrcLibResponse> = list
        .into_iter()
        .filter(|item| {
            item.synced_lyrics
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        })
        .collect();
    if synced_items.is_empty() {
        return None;
    }
    if duration_secs > 0 {
        synced_items.sort_by(|a, b| {
            let da = a.duration.map(|d| (d - target).abs()).unwrap_or(999.0);
            let db = b.duration.map(|d| (d - target).abs()).unwrap_or(999.0);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
    }
    synced_items.into_iter().next()
}

pub async fn fetch_lrclib_lyrics(
    http: &Client,
    video_id: &str,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_secs: u64,
) -> Option<SyncedLyrics> {
    // Only trust cache immediately when it already has real synced timestamps
    if let Some(cached) = load_cached_lyrics(video_id) {
        if cached.synced && !cached.lines.is_empty() {
            return Some(cached);
        }
    }

    let cleaned_artist = clean_artist(artist);
    let mut cleaned_title = clean_title(title);
    // If YouTube title is "Artist - Track", strip the leading artist prefix
    if !cleaned_artist.is_empty() {
        let prefix = format!("{} - ", cleaned_artist.to_ascii_lowercase());
        if cleaned_title.to_ascii_lowercase().starts_with(&prefix) {
            cleaned_title = cleaned_title[prefix.len()..].trim().to_string();
        }
    }

    // 1. Exact lookup (/api/get)
    let mut req = http
        .get("https://lrclib.net/api/get")
        .timeout(Duration::from_secs(6))
        .header(
            "User-Agent",
            "ytmdesktop-rs/3.0 (https://github.com/ytmdesktop)",
        )
        .query(&[
            ("track_name", cleaned_title.as_str()),
            ("artist_name", cleaned_artist.as_str()),
        ]);
    if let Some(alb) = album.filter(|a| !a.trim().is_empty()) {
        req = req.query(&[("album_name", alb)]);
    }
    if duration_secs > 0 {
        let dur_str = duration_secs.to_string();
        req = req.query(&[("duration", dur_str.as_str())]);
    }

    let mut candidate = match req.send().await {
        Ok(resp) if resp.status().is_success() => {
            resp.json::<LrcLibResponse>().await.ok().filter(|r| {
                r.synced_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
            })
        }
        _ => None,
    };

    // 2. Structured search (/api/search?track_name=&artist_name=) picking closest duration
    if candidate.is_none() {
        if let Ok(resp) = http
            .get("https://lrclib.net/api/search")
            .timeout(Duration::from_secs(6))
            .header(
                "User-Agent",
                "ytmdesktop-rs/3.0 (https://github.com/ytmdesktop)",
            )
            .query(&[
                ("track_name", cleaned_title.as_str()),
                ("artist_name", cleaned_artist.as_str()),
            ])
            .send()
            .await
        {
            if resp.status().is_success() {
                let list = resp
                    .json::<Vec<LrcLibResponse>>()
                    .await
                    .ok()
                    .unwrap_or_default();
                candidate = pick_best_lrclib_match(list, duration_secs);
            }
        }
    }

    // 3. Broad query search (/api/search?q=track artist) picking closest duration
    if candidate.is_none() {
        let q = if cleaned_artist.is_empty() {
            cleaned_title.clone()
        } else {
            format!("{cleaned_title} {cleaned_artist}")
        };
        if let Ok(resp) = http
            .get("https://lrclib.net/api/search")
            .timeout(Duration::from_secs(6))
            .header(
                "User-Agent",
                "ytmdesktop-rs/3.0 (https://github.com/ytmdesktop)",
            )
            .query(&[("q", q.as_str())])
            .send()
            .await
        {
            if resp.status().is_success() {
                let list = resp
                    .json::<Vec<LrcLibResponse>>()
                    .await
                    .ok()
                    .unwrap_or_default();
                candidate = pick_best_lrclib_match(list, duration_secs);
            }
        }
    }

    // 4. Title-only search as last resort (when channel name != official artist name)
    if candidate.is_none() && !cleaned_title.is_empty() {
        if let Ok(resp) = http
            .get("https://lrclib.net/api/search")
            .timeout(Duration::from_secs(6))
            .header(
                "User-Agent",
                "ytmdesktop-rs/3.0 (https://github.com/ytmdesktop)",
            )
            .query(&[("q", cleaned_title.as_str())])
            .send()
            .await
        {
            if resp.status().is_success() {
                let list = resp
                    .json::<Vec<LrcLibResponse>>()
                    .await
                    .ok()
                    .unwrap_or_default();
                candidate = pick_best_lrclib_match(list, duration_secs);
            }
        }
    }

    let item = candidate?;
    let result = if let Some(ref synced_raw) = item.synced_lyrics {
        let lines = parse_lrc(synced_raw);
        if !lines.is_empty() {
            SyncedLyrics {
                lines,
                plain: item.plain_lyrics,
                source: "LRCLib".to_string(),
                synced: true,
            }
        } else if let Some(plain) = item.plain_lyrics {
            SyncedLyrics {
                lines: Vec::new(),
                plain: Some(plain),
                source: "LRCLib".to_string(),
                synced: false,
            }
        } else {
            return None;
        }
    } else if let Some(plain) = item.plain_lyrics {
        SyncedLyrics {
            lines: Vec::new(),
            plain: Some(plain),
            source: "LRCLib".to_string(),
            synced: false,
        }
    } else {
        return None;
    };

    debug!(
        "Fetched lyrics from LRCLib for {video_id} (synced={})",
        result.synced
    );
    save_cached_lyrics(video_id, &result);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lrc_timestamps_and_sorts() {
        let sample = "[00:12.50]Line two\n[00:05.00]Line one\n[01:02.250]Line three\n";
        let lines = parse_lrc(sample);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].text, "Line one");
        assert!((lines[0].time_secs - 5.0).abs() < 1e-3);
        assert_eq!(lines[1].text, "Line two");
        assert!((lines[1].time_secs - 12.5).abs() < 1e-3);
        assert_eq!(lines[2].text, "Line three");
        assert!((lines[2].time_secs - 62.25).abs() < 1e-3);

        let synced = SyncedLyrics {
            lines,
            plain: None,
            source: "LRCLib".into(),
            synced: true,
        };
        assert_eq!(synced.active_line_index(4.0, 0), None);
        assert_eq!(synced.active_line_index(6.0, 0), Some(0));
        assert_eq!(synced.active_line_index(13.0, 0), Some(1));
        assert_eq!(synced.active_line_index(12.0, 1000), Some(1));
    }
}
