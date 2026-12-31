use reqwest::Client;
use serde::Deserialize;
use std::time::Duration;
use tracing::debug;
use ytmd_core::SponsorSegment;

#[derive(Debug, Deserialize)]
struct ApiSegment {
    segment: [f64; 2],
    category: String,
}

pub async fn fetch_sponsor_segments(http: &Client, video_id: &str) -> Vec<SponsorSegment> {
    let url = format!(
        "https://sponsor.ajay.app/api/skipSegments?videoID={video_id}&categories=[\"music_offtopic\",\"sponsor\",\"intro\",\"outro\",\"selfpromo\",\"interaction\"]"
    );
    let resp = match http
        .get(&url)
        .timeout(Duration::from_secs(4))
        .header("User-Agent", "ytmdesktop-rs/3.0")
        .send()
        .await
    {
        Ok(r) if r.status().is_success() => r,
        _ => return Vec::new(),
    };

    let parsed: Vec<ApiSegment> = match resp.json().await {
        Ok(list) => list,
        Err(_) => return Vec::new(),
    };

    let mut segments: Vec<SponsorSegment> = parsed
        .into_iter()
        .filter(|s| s.segment[1] > s.segment[0] + 0.5)
        .map(|s| SponsorSegment {
            start_secs: s.segment[0],
            end_secs: s.segment[1],
            category: s.category,
        })
        .collect();

    segments.sort_by(|a, b| {
        a.start_secs
            .partial_cmp(&b.start_secs)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    debug!(
        "SponsorBlock loaded {} segments for {video_id}",
        segments.len()
    );
    segments
}
