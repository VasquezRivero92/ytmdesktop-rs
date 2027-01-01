use crate::types::AudioStreamInfo;
use serde_json::Value;
use ytmd_core::{
    AccountInfo, AlbumOrPlaylistDetail, LikeStatus, PlayerQueueItem, SearchResultItem,
    SearchResultKind, ShelfItem, ShelfSection, Thumbnail,
};

fn text_from_runs(v: &Value) -> String {
    if let Some(s) = v.get("simpleText").and_then(|x| x.as_str()) {
        return s.to_string();
    }
    if let Some(runs) = v.get("runs").and_then(|x| x.as_array()) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

fn parse_thumbnails(v: &Value) -> Vec<Thumbnail> {
    let arr = v
        .get("thumbnails")
        .or_else(|| v.get("thumbnail").and_then(|t| t.get("thumbnails")))
        .or_else(|| {
            v.get("musicThumbnailRenderer")
                .and_then(|t| t.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
        })
        .or_else(|| {
            v.get("thumbnailRenderer")
                .and_then(|t| t.get("musicThumbnailRenderer"))
                .and_then(|t| t.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
        })
        .and_then(|x| x.as_array());

    let Some(arr) = arr else {
        return Vec::new();
    };

    arr.iter()
        .filter_map(|t| {
            let url = t.get("url")?.as_str()?.to_string();
            let width = t.get("width").and_then(|w| w.as_u64()).unwrap_or(120) as u32;
            let height = t.get("height").and_then(|h| h.as_u64()).unwrap_or(120) as u32;
            Some(Thumbnail { url, width, height })
        })
        .collect()
}

pub fn parse_duration_secs(text: &str) -> u64 {
    let mut total = 0u64;
    for (index, part) in text.trim().split(':').enumerate() {
        if index > 2 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return 0;
        }
        let Ok(value) = part.parse::<u64>() else {
            return 0;
        };
        if index > 0 && value >= 60 {
            return 0;
        }
        let Some(next) = total.checked_mul(60).and_then(|n| n.checked_add(value)) else {
            return 0;
        };
        total = next;
    }
    total
}

#[test]
fn duration_rejects_invalid_fields_and_overflow() {
    for input in [
        "1:invalid:30",
        "1::30",
        "1:60",
        "1:60:00",
        "+7",
        "1:2:3:4",
        "18446744073709551615:00",
        "307445734561825860:16",
    ] {
        assert_eq!(parse_duration_secs(input), 0, "{input}");
    }
    assert_eq!(parse_duration_secs("307445734561825860:15"), u64::MAX);
    assert_eq!(parse_duration_secs(" 1:02:03 "), 3723);
    assert_eq!(parse_duration_secs("90"), 90);
}

fn collect_objects_by_key<'a>(val: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                out.push(found);
            }
            for v in map.values() {
                collect_objects_by_key(v, key, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_objects_by_key(v, key, out);
            }
        }
        _ => {}
    }
}

pub fn parse_search_results(root: &Value) -> Vec<SearchResultItem> {
    let mut renderers = Vec::new();
    collect_objects_by_key(root, "musicResponsiveListItemRenderer", &mut renderers);

    let mut results = Vec::new();
    for r in renderers {
        let flex_cols = r
            .get("flexColumns")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();
        let title = flex_cols
            .first()
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|c| c.get("text"))
            .map(text_from_runs)
            .unwrap_or_default();

        if title.is_empty() {
            continue;
        }

        let subtitle = flex_cols
            .get(1)
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|c| c.get("text"))
            .map(text_from_runs)
            .unwrap_or_default();

        let video_id = r
            .get("playlistItemData")
            .and_then(|d| d.get("videoId"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                r.get("overlay")
                    .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                    .and_then(|o| o.get("content"))
                    .and_then(|o| o.get("musicPlayButtonRenderer"))
                    .and_then(|o| o.get("playNavigationEndpoint"))
                    .and_then(|o| o.get("watchEndpoint"))
                    .and_then(|o| o.get("videoId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });

        let nav_browse_id = r
            .get("navigationEndpoint")
            .and_then(|n| n.get("browseEndpoint"))
            .and_then(|b| b.get("browseId"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let playlist_id = r
            .get("navigationEndpoint")
            .and_then(|n| n.get("watchPlaylistEndpoint"))
            .and_then(|w| w.get("playlistId"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                r.get("overlay")
                    .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                    .and_then(|o| o.get("content"))
                    .and_then(|o| o.get("musicPlayButtonRenderer"))
                    .and_then(|o| o.get("playNavigationEndpoint"))
                    .and_then(|o| o.get("watchPlaylistEndpoint"))
                    .and_then(|w| w.get("playlistId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            });

        let kind = if video_id.is_some() {
            if subtitle.to_lowercase().contains("video") {
                SearchResultKind::Video
            } else {
                SearchResultKind::Song
            }
        } else if let Some(bid) = nav_browse_id.as_deref() {
            if bid.starts_with("MPRE") || bid.starts_with("OLAK") {
                SearchResultKind::Album
            } else if bid.starts_with("UC") {
                SearchResultKind::Artist
            } else if bid.starts_with("VL") || bid.starts_with("PL") {
                SearchResultKind::Playlist
            } else {
                SearchResultKind::Unknown
            }
        } else {
            SearchResultKind::Unknown
        };

        let duration_seconds = subtitle
            .split('•')
            .next_back()
            .map(parse_duration_secs)
            .filter(|&d| d > 0);

        let thumbnails = parse_thumbnails(r.get("thumbnail").unwrap_or(r));
        let is_explicit = r
            .get("badges")
            .and_then(|b| b.as_array())
            .map(|arr| {
                arr.iter().any(|badge| {
                    badge
                        .pointer("/musicInlineBadgeRenderer/icon/iconType")
                        .and_then(|v| v.as_str())
                        == Some("MUSIC_EXPLICIT_BADGE")
                })
            })
            .unwrap_or(false);

        results.push(SearchResultItem {
            kind,
            title,
            subtitle,
            video_id,
            browse_id: nav_browse_id,
            playlist_id,
            thumbnails,
            duration_seconds,
            is_explicit,
        });
    }

    results
}

pub fn parse_home_shelves(root: &Value) -> Vec<ShelfSection> {
    let mut carousels = Vec::new();
    collect_objects_by_key(root, "musicCarouselShelfRenderer", &mut carousels);

    let mut sections = Vec::new();
    for shelf in carousels {
        let title = shelf
            .get("header")
            .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"))
            .and_then(|h| h.get("title"))
            .map(text_from_runs)
            .unwrap_or_else(|| "Recomendado".to_string());

        let contents = shelf
            .get("contents")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();

        let mut items = Vec::new();
        for c in contents {
            if let Some(two_row) = c.get("musicTwoRowItemRenderer") {
                let item_title = two_row.get("title").map(text_from_runs).unwrap_or_default();
                if item_title.is_empty() {
                    continue;
                }
                let subtitle = two_row
                    .get("subtitle")
                    .map(text_from_runs)
                    .unwrap_or_default();
                let video_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("watchEndpoint"))
                    .and_then(|w| w.get("videoId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let browse_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("browseEndpoint"))
                    .and_then(|b| b.get("browseId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let playlist_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("watchEndpoint"))
                    .and_then(|w| w.get("playlistId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let thumbnails = parse_thumbnails(two_row);

                items.push(ShelfItem {
                    title: item_title,
                    subtitle,
                    video_id,
                    browse_id,
                    playlist_id,
                    thumbnails,
                });
            } else if let Some(list_item) = c.get("musicResponsiveListItemRenderer") {
                let flex_cols = list_item
                    .get("flexColumns")
                    .and_then(|x| x.as_array())
                    .cloned()
                    .unwrap_or_default();
                let item_title = flex_cols
                    .first()
                    .and_then(|col| col.get("musicResponsiveListItemFlexColumnRenderer"))
                    .and_then(|col| col.get("text"))
                    .map(text_from_runs)
                    .unwrap_or_default();
                if item_title.is_empty() {
                    continue;
                }
                let subtitle = flex_cols
                    .get(1)
                    .and_then(|col| col.get("musicResponsiveListItemFlexColumnRenderer"))
                    .and_then(|col| col.get("text"))
                    .map(text_from_runs)
                    .unwrap_or_default();
                let video_id = list_item
                    .get("playlistItemData")
                    .and_then(|d| d.get("videoId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let thumbnails = parse_thumbnails(list_item.get("thumbnail").unwrap_or(list_item));
                items.push(ShelfItem {
                    title: item_title,
                    subtitle,
                    video_id,
                    browse_id: None,
                    playlist_id: None,
                    thumbnails,
                });
            }
        }

        if !items.is_empty() {
            sections.push(ShelfSection { title, items });
        }
    }

    sections
}

pub fn parse_playlist_or_album(browse_id: &str, root: &Value) -> AlbumOrPlaylistDetail {
    let mut header_title = String::new();
    let mut header_subtitle = String::new();
    let mut header_thumbs = Vec::new();

    let mut headers = Vec::new();
    collect_objects_by_key(root, "musicResponsiveHeaderRenderer", &mut headers);
    if headers.is_empty() {
        collect_objects_by_key(root, "musicDetailHeaderRenderer", &mut headers);
    }
    if let Some(h) = headers.first() {
        header_title = h.get("title").map(text_from_runs).unwrap_or_default();
        header_subtitle = h.get("subtitle").map(text_from_runs).unwrap_or_default();
        header_thumbs = parse_thumbnails(h.get("thumbnail").unwrap_or(h));
    }

    let mut list_items = Vec::new();
    collect_objects_by_key(root, "musicResponsiveListItemRenderer", &mut list_items);

    let mut tracks = Vec::new();
    for item in list_items {
        let video_id = item
            .get("playlistItemData")
            .and_then(|d| d.get("videoId"))
            .and_then(|v| v.as_str())
            .or_else(|| {
                item.get("overlay")
                    .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                    .and_then(|o| o.get("content"))
                    .and_then(|o| o.get("musicPlayButtonRenderer"))
                    .and_then(|o| o.get("playNavigationEndpoint"))
                    .and_then(|o| o.get("watchEndpoint"))
                    .and_then(|o| o.get("videoId"))
                    .and_then(|v| v.as_str())
            })
            .map(|s| s.to_string());

        let Some(video_id) = video_id else {
            continue;
        };

        let flex_cols = item
            .get("flexColumns")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();

        let title = flex_cols
            .first()
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|c| c.get("text"))
            .map(text_from_runs)
            .unwrap_or_else(|| "Sin título".to_string());

        let author = flex_cols
            .get(1)
            .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
            .and_then(|c| c.get("text"))
            .map(text_from_runs)
            .unwrap_or_else(|| header_subtitle.clone());

        let duration = item
            .get("fixedColumns")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
            .and_then(|c| c.get("musicResponsiveListItemFixedColumnRenderer"))
            .and_then(|c| c.get("text"))
            .map(text_from_runs)
            .unwrap_or_default();

        let duration_seconds = parse_duration_secs(&duration);
        let mut thumbnails = parse_thumbnails(item.get("thumbnail").unwrap_or(item));
        if thumbnails.is_empty() {
            thumbnails = header_thumbs.clone();
        }

        tracks.push(PlayerQueueItem {
            thumbnails,
            title,
            author,
            duration,
            duration_seconds,
            selected: false,
            video_id,
            album: Some(header_title.clone()),
            album_id: Some(browse_id.to_string()),
            channel_id: None,
            counterparts: None,
        });
    }

    let playlist_id = browse_id
        .strip_prefix("VL")
        .map(|s| s.to_string())
        .or_else(|| Some(browse_id.to_string()));

    AlbumOrPlaylistDetail {
        browse_id: browse_id.to_string(),
        playlist_id,
        title: if header_title.is_empty() {
            "Colección".to_string()
        } else {
            header_title
        },
        subtitle: header_subtitle,
        description: None,
        thumbnails: header_thumbs,
        tracks,
    }
}

fn parse_like_status_str(s: &str) -> Option<LikeStatus> {
    match s.trim().to_ascii_uppercase().as_str() {
        "LIKE" => Some(LikeStatus::Like),
        "DISLIKE" => Some(LikeStatus::Dislike),
        "INDIFFERENT" | "NONE" => Some(LikeStatus::Indifferent),
        _ => None,
    }
}

pub fn parse_watch_like_status(root: &Value, video_id: Option<&str>) -> Option<LikeStatus> {
    // 1. likeButtonRenderer (prefer matching target.videoId, otherwise first with likeStatus)
    let mut like_buttons = Vec::new();
    collect_objects_by_key(root, "likeButtonRenderer", &mut like_buttons);
    let mut fallback_btn_status = None;
    for btn in &like_buttons {
        let Some(status_str) = btn.get("likeStatus").and_then(|s| s.as_str()) else {
            continue;
        };
        let Some(parsed) = parse_like_status_str(status_str) else {
            continue;
        };
        let target_vid = btn
            .get("target")
            .and_then(|t| t.get("videoId"))
            .and_then(|v| v.as_str());
        if video_id.is_some() && target_vid == video_id {
            return Some(parsed);
        }
        if fallback_btn_status.is_none() {
            fallback_btn_status = Some(parsed);
        }
    }
    if let Some(status) = fallback_btn_status {
        return Some(status);
    }

    // 2. likeStatusEntity (frameworkUpdates.entityBatchUpdate.mutations)
    let mut like_entities = Vec::new();
    collect_objects_by_key(root, "likeStatusEntity", &mut like_entities);
    for entity in like_entities {
        if let Some(status_str) = entity.get("likeStatus").and_then(|s| s.as_str()) {
            if let Some(parsed) = parse_like_status_str(status_str) {
                return Some(parsed);
            }
        }
    }

    // 3. Selected playlistPanelVideoRenderer -> menu -> toggleMenuServiceItemRenderer
    let mut panel_items = Vec::new();
    collect_objects_by_key(root, "playlistPanelVideoRenderer", &mut panel_items);
    let selected_item = panel_items
        .iter()
        .find(|p| {
            let vid = p.get("videoId").and_then(|v| v.as_str());
            let is_selected = p.get("selected").and_then(|s| s.as_bool()).unwrap_or(false);
            (video_id.is_some() && vid == video_id) || is_selected
        })
        .copied();
    if let Some(item) = selected_item {
        if let Some(menu) = item.get("menu") {
            let mut toggles = Vec::new();
            collect_objects_by_key(menu, "toggleMenuServiceItemRenderer", &mut toggles);
            for t in toggles {
                if !t
                    .get("isToggled")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false)
                {
                    continue;
                }
                let ep_status = t
                    .get("defaultServiceEndpoint")
                    .and_then(|e| e.get("likeEndpoint"))
                    .and_then(|l| l.get("status"))
                    .and_then(|s| s.as_str())
                    .and_then(parse_like_status_str);
                if let Some(st) = ep_status {
                    if st != LikeStatus::Indifferent {
                        return Some(st);
                    }
                }
                if let Some(icon_type) = t
                    .get("defaultIcon")
                    .and_then(|i| i.get("iconType"))
                    .and_then(|s| s.as_str())
                {
                    if icon_type == "LIKE" {
                        return Some(LikeStatus::Like);
                    } else if icon_type == "DISLIKE" {
                        return Some(LikeStatus::Dislike);
                    }
                }
            }
        }
    }

    None
}

pub fn parse_watch_next(
    root: &Value,
    video_id: Option<&str>,
) -> (Vec<PlayerQueueItem>, Option<String>, Option<LikeStatus>) {
    let mut panel_items = Vec::new();
    collect_objects_by_key(root, "playlistPanelVideoRenderer", &mut panel_items);

    let mut queue = Vec::new();
    for p in panel_items {
        let Some(video_id) = p.get("videoId").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = p.get("title").map(text_from_runs).unwrap_or_default();
        let author = p
            .get("shortBylineText")
            .or_else(|| p.get("longBylineText"))
            .map(text_from_runs)
            .unwrap_or_default();
        let duration = p.get("lengthText").map(text_from_runs).unwrap_or_default();
        let duration_seconds = parse_duration_secs(&duration);
        let selected = p.get("selected").and_then(|s| s.as_bool()).unwrap_or(false);
        let thumbnails = parse_thumbnails(p);

        queue.push(PlayerQueueItem {
            thumbnails,
            title,
            author,
            duration,
            duration_seconds,
            selected,
            video_id: video_id.to_string(),
            album: None,
            album_id: None,
            channel_id: None,
            counterparts: None,
        });
    }

    // Extract lyrics browseId if present
    let mut tabs = Vec::new();
    collect_objects_by_key(root, "tabRenderer", &mut tabs);
    let mut lyrics_browse_id = None;
    for tab in tabs {
        let title = tab
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_lowercase();
        if title.contains("lyric") || title.contains("letra") {
            if let Some(bid) = tab
                .get("endpoint")
                .and_then(|e| e.get("browseEndpoint"))
                .and_then(|b| b.get("browseId"))
                .and_then(|v| v.as_str())
            {
                lyrics_browse_id = Some(bid.to_string());
                break;
            }
        }
    }

    let like_status = parse_watch_like_status(root, video_id);
    (queue, lyrics_browse_id, like_status)
}

pub fn parse_lyrics(root: &Value) -> Option<String> {
    let mut shelf = Vec::new();
    collect_objects_by_key(root, "musicDescriptionShelfRenderer", &mut shelf);
    if let Some(first) = shelf.first() {
        let text = first.get("description").map(text_from_runs)?;
        if !text.is_empty() {
            return Some(text);
        }
    }
    None
}

pub fn parse_account_info(root: &Value) -> Option<AccountInfo> {
    let mut headers = Vec::new();
    for key in [
        "activeAccountHeaderRenderer",
        "googleAccountHeaderRenderer",
        "accountHeaderRenderer",
    ] {
        collect_objects_by_key(root, key, &mut headers);
    }
    let h = headers.first()?;

    let name = h
        .get("accountName")
        .or_else(|| h.get("name"))
        .map(text_from_runs)?;
    if name.trim().is_empty() {
        return None;
    }
    let handle = h
        .get("channelHandle")
        .or_else(|| h.get("email"))
        .map(text_from_runs)
        .filter(|s| !s.trim().is_empty());
    let avatar_url = h
        .get("accountPhoto")
        .or_else(|| h.get("avatar"))
        .or_else(|| h.get("photo"))
        .map(parse_thumbnails)
        .and_then(|t| t.into_iter().last())
        .map(|t| {
            let u = t.url.trim();
            if u.starts_with("//") {
                format!("https:{u}")
            } else {
                u.to_string()
            }
        })
        .filter(|u| !u.is_empty());

    Some(AccountInfo {
        name,
        handle,
        avatar_url,
    })
}

pub fn parse_grid_shelves(root: &Value, fallback_title: &str) -> Vec<ShelfSection> {
    let mut grids = Vec::new();
    collect_objects_by_key(root, "gridRenderer", &mut grids);

    let mut sections = Vec::new();
    for grid in grids {
        let Some(arr) = grid.get("items").and_then(|i| i.as_array()) else {
            continue;
        };
        let mut items = Vec::new();
        for c in arr {
            if let Some(two_row) = c.get("musicTwoRowItemRenderer") {
                let item_title = two_row.get("title").map(text_from_runs).unwrap_or_default();
                if item_title.is_empty() {
                    continue;
                }
                let subtitle = two_row
                    .get("subtitle")
                    .map(text_from_runs)
                    .unwrap_or_default();
                let video_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("watchEndpoint"))
                    .and_then(|w| w.get("videoId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let browse_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("browseEndpoint"))
                    .and_then(|b| b.get("browseId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let playlist_id = two_row
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("watchEndpoint"))
                    .and_then(|w| w.get("playlistId"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let thumbnails = parse_thumbnails(two_row);
                items.push(ShelfItem {
                    title: item_title,
                    subtitle,
                    video_id,
                    browse_id,
                    playlist_id,
                    thumbnails,
                });
            }
        }
        if !items.is_empty() {
            sections.push(ShelfSection {
                title: fallback_title.to_string(),
                items,
            });
        }
    }
    sections
}

pub fn pick_best_audio_stream(root: &Value) -> Option<AudioStreamInfo> {
    pick_audio_stream_candidates(root).into_iter().next()
}

pub fn pick_audio_stream_candidates(root: &Value) -> Vec<AudioStreamInfo> {
    let Some(streaming_data) = root.get("streamingData") else {
        return Vec::new();
    };

    let video_details = root.get("videoDetails");
    let title = video_details
        .and_then(|v| v.get("title"))
        .and_then(|t| t.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let author = video_details
        .and_then(|v| v.get("author"))
        .and_then(|t| t.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let channel_id = video_details
        .and_then(|v| v.get("channelId"))
        .and_then(|t| t.as_str())
        .unwrap_or("")
        .to_string();
    let duration_seconds = video_details
        .and_then(|v| v.get("lengthSeconds"))
        .and_then(|l| l.as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let thumbnails = video_details.map(parse_thumbnails).unwrap_or_default();

    let build_info = |f: &Value, bitrate: u64, default_mime: &str| -> Option<AudioStreamInfo> {
        let url = f.get("url")?.as_str()?.to_string();
        let mime_type = f
            .get("mimeType")
            .and_then(|m| m.as_str())
            .unwrap_or(default_mime)
            .to_string();
        let content_length = f
            .get("contentLength")
            .and_then(|c| c.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&n| n > 0);

        Some(AudioStreamInfo {
            url,
            mime_type,
            user_agent: String::new(),
            bitrate,
            content_length,
            duration_seconds,
            title: title.clone(),
            author: author.clone(),
            channel_id: channel_id.clone(),
            thumbnails: thumbnails.clone(),
        })
    };

    let mut out = Vec::new();

    if let Some(formats) = streaming_data
        .get("adaptiveFormats")
        .and_then(|f| f.as_array())
    {
        let mut candidates: Vec<(&Value, u64, u64, u8, bool)> = Vec::new();
        for f in formats {
            let Some(url) = f.get("url").and_then(|u| u.as_str()) else {
                continue;
            };
            if url.is_empty() {
                continue;
            }
            let mime = f.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
            if !mime.starts_with("audio/") {
                continue;
            }
            let lower_mime = mime.to_ascii_lowercase();
            // symphonia 0.5 in ytmd-audio does not bundle an Opus decoder; skip Opus
            // when picking direct streams so playback never fails with an unsupported codec.
            if lower_mime.contains("opus") {
                continue;
            }
            let bitrate = f
                .get("bitrate")
                .and_then(|b| b.as_u64())
                .or_else(|| f.get("averageBitrate").and_then(|b| b.as_u64()))
                .unwrap_or(0);
            let avg_bitrate = f
                .get("averageBitrate")
                .and_then(|b| b.as_u64())
                .unwrap_or(bitrate);
            let quality_rank: u8 = match f.get("audioQuality").and_then(|q| q.as_str()) {
                Some("AUDIO_QUALITY_HIGH") => 3,
                Some("AUDIO_QUALITY_MEDIUM") => 2,
                Some("AUDIO_QUALITY_LOW") => 1,
                _ => 0,
            };
            // Prefer audio/mp4 (AAC in MP4 container: itag 141 = 256kbps Premium, itag 140 = 128kbps Free)
            let is_mp4 = lower_mime.starts_with("audio/mp4");
            candidates.push((f, bitrate, avg_bitrate, quality_rank, is_mp4));
        }

        // Order: MP4/AAC first, then highest audioQuality tier, then highest bitrate / avg bitrate
        candidates.sort_by(|a, b| {
            b.4.cmp(&a.4)
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
        });

        // Push ALL adaptive audio candidates in descending quality order so if the
        // highest tier (e.g. 256kbps) fails the >1MB probe, we fall back to the next
        // best adaptive audio stream (e.g. 128kbps) before ever using muxed itag 18.
        for (cand, bitrate, _, _, _) in candidates {
            if let Some(info) = build_info(cand, bitrate, "audio/mp4") {
                out.push(info);
            }
        }
    }

    if let Some(formats) = streaming_data.get("formats").and_then(|f| f.as_array()) {
        let mut muxed_candidates: Vec<(&Value, bool, bool, u64)> = Vec::new();
        for f in formats {
            let Some(url) = f.get("url").and_then(|u| u.as_str()) else {
                continue;
            };
            if url.is_empty() {
                continue;
            }
            let mime = f.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
            let itag = f.get("itag").and_then(|i| i.as_u64()).unwrap_or(0);
            if !mime.contains("mp4") && itag != 18 {
                continue;
            }
            let is_itag_18 = itag == 18;
            let has_mp4a = mime.contains("mp4a");
            let bitrate = f
                .get("bitrate")
                .and_then(|b| b.as_u64())
                .unwrap_or(u64::MAX);
            muxed_candidates.push((f, is_itag_18, has_mp4a, bitrate));
        }

        muxed_candidates.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });

        if let Some((best, _, _, bitrate)) = muxed_candidates.into_iter().next() {
            if let Some(info) = build_info(best, bitrate, "video/mp4") {
                out.push(info);
            }
        }
    }

    out
}

pub fn pick_best_video_stream(root: &Value) -> Option<String> {
    pick_video_stream_candidates(root).into_iter().next()
}

pub fn pick_video_stream_candidates(root: &Value) -> Vec<String> {
    let Some(streaming_data) = root.get("streamingData") else {
        return Vec::new();
    };
    let mut out = Vec::new();

    if let Some(formats) = streaming_data
        .get("adaptiveFormats")
        .and_then(|f| f.as_array())
    {
        // Prefer MP4/AVC <=720p closest to 480p (matching the 854x480 stage) for fast
        // startup and low CPU/bandwidth, then other MP4/WebM <=1080p as fallback.
        let mut adaptive: Vec<(String, u8, i64)> = Vec::new();
        for f in formats {
            let Some(url) = f.get("url").and_then(|u| u.as_str()) else {
                continue;
            };
            if url.is_empty() {
                continue;
            }
            let mime = f.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
            if !mime.starts_with("video/") {
                continue;
            }
            let height = f.get("height").and_then(|h| h.as_i64()).unwrap_or(0);
            if height <= 0 || height > 1080 {
                continue;
            }
            let tier: u8 =
                if mime.starts_with("video/mp4") && mime.contains("avc1") && height <= 720 {
                    0
                } else if mime.starts_with("video/mp4") && height <= 720 {
                    1
                } else if mime.starts_with("video/mp4") && mime.contains("avc1") {
                    2
                } else if mime.starts_with("video/webm") && height <= 720 {
                    3
                } else if mime.starts_with("video/mp4") {
                    4
                } else {
                    5
                };
            let dist_from_480 = (480 - height).abs();
            adaptive.push((url.to_string(), tier, dist_from_480));
        }
        adaptive.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
        for (u, _, _) in adaptive.into_iter().take(4) {
            if !out.iter().any(|existing| existing == &u) {
                out.push(u);
            }
        }
    }

    if let Some(formats) = streaming_data.get("formats").and_then(|f| f.as_array()) {
        let mut muxed: Vec<(String, bool, bool, u64)> = Vec::new();
        for f in formats {
            let Some(url) = f.get("url").and_then(|u| u.as_str()) else {
                continue;
            };
            if url.is_empty() {
                continue;
            }
            let mime = f.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
            let itag = f.get("itag").and_then(|i| i.as_u64()).unwrap_or(0);
            if !mime.contains("video/") && itag != 18 {
                continue;
            }
            let is_itag_18 = itag == 18;
            let has_mp4a = mime.contains("mp4a");
            let bitrate = f
                .get("bitrate")
                .and_then(|b| b.as_u64())
                .unwrap_or(u64::MAX);
            muxed.push((url.to_string(), is_itag_18, has_mp4a, bitrate));
        }
        muxed.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        for (u, _, _, _) in muxed.into_iter().take(2) {
            if !out.iter().any(|existing| existing == &u) {
                out.push(u);
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn duration_parsing() {
        assert_eq!(parse_duration_secs("3:45"), 225);
        assert_eq!(parse_duration_secs("1:02:03"), 3723);
        assert_eq!(parse_duration_secs("bad"), 0);
    }

    #[test]
    fn picks_highest_bitrate_mp4_audio() {
        let player = json!({
            "videoDetails": {
                "title": "Test Song",
                "author": "Test Artist",
                "channelId": "UC1",
                "lengthSeconds": "210"
            },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "video/mp4; codecs=\"avc1\"",
                        "bitrate": 1000000,
                        "url": "https://example.com/video"
                    },
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000,
                        "url": "https://example.com/opus"
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 128000,
                        "contentLength": "3456789",
                        "url": "https://example.com/aac"
                    }
                ]
            }
        });
        let best = pick_best_audio_stream(&player).unwrap();
        assert_eq!(best.url, "https://example.com/aac");
        assert_eq!(best.content_length, Some(3456789));
        assert_eq!(best.duration_seconds, 210);
    }

    #[test]
    fn orders_premium_256k_before_128k_before_muxed_and_skips_opus() {
        let player = json!({
            "videoDetails": {
                "title": "HQ Song",
                "author": "Artist",
                "channelId": "UC1",
                "lengthSeconds": "180"
            },
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "itag": 251,
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "audioQuality": "AUDIO_QUALITY_MEDIUM",
                        "bitrate": 160000,
                        "url": "https://example.com/opus160"
                    },
                    {
                        "itag": 140,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "audioQuality": "AUDIO_QUALITY_MEDIUM",
                        "bitrate": 129000,
                        "averageBitrate": 128000,
                        "url": "https://example.com/aac128"
                    },
                    {
                        "itag": 141,
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "audioQuality": "AUDIO_QUALITY_HIGH",
                        "bitrate": 258000,
                        "averageBitrate": 256000,
                        "url": "https://example.com/aac256"
                    }
                ],
                "formats": [
                    {
                        "itag": 18,
                        "mimeType": "video/mp4; codecs=\"avc1.42001E, mp4a.40.2\"",
                        "bitrate": 500000,
                        "url": "https://example.com/muxed18"
                    }
                ]
            }
        });
        let candidates = pick_audio_stream_candidates(&player);
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].url, "https://example.com/aac256");
        assert_eq!(candidates[1].url, "https://example.com/aac128");
        assert_eq!(candidates[2].url, "https://example.com/muxed18");
    }

    #[test]
    fn parses_search_results_fixture() {
        let search_json = json!({
            "contents": {
                "tabbedSearchResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [{
                                        "musicShelfRenderer": {
                                            "contents": [{
                                                "musicResponsiveListItemRenderer": {
                                                    "playlistItemData": { "videoId": "dQw4w9WgXcQ" },
                                                    "flexColumns": [
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Never Gonna Give You Up" }] } } },
                                                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Rick Astley • 3:33" }] } } }
                                                    ],
                                                    "thumbnail": {
                                                        "musicThumbnailRenderer": {
                                                            "thumbnail": { "thumbnails": [{ "url": "https://img/1.jpg", "width": 120, "height": 120 }] }
                                                        }
                                                    }
                                                }
                                            }]
                                        }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let items = parse_search_results(&search_json);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].video_id.as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(items[0].duration_seconds, Some(213));
        assert_eq!(items[0].thumbnails.len(), 1);
        assert_eq!(items[0].thumbnails[0].url, "https://img/1.jpg");
    }

    #[test]
    fn parses_account_info_fixture() {
        let menu = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Carlos Music" }] },
                                    "channelHandle": { "runs": [{ "text": "@carlos" }] },
                                    "accountPhoto": { "thumbnails": [{ "url": "https://img/av.jpg", "width": 88, "height": 88 }] }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let acc = parse_account_info(&menu).unwrap();
        assert_eq!(acc.name, "Carlos Music");
        assert_eq!(acc.handle.as_deref(), Some("@carlos"));
        assert_eq!(acc.avatar_url.as_deref(), Some("https://img/av.jpg"));
    }

    #[test]
    fn parses_watch_like_status_from_like_button_renderer() {
        let like_json = json!({
            "playerOverlays": {
                "playerOverlayRenderer": {
                    "actions": [{
                        "likeButtonRenderer": {
                            "target": { "videoId": "vid1" },
                            "likeStatus": "LIKE"
                        }
                    }]
                }
            }
        });
        assert_eq!(
            parse_watch_like_status(&like_json, Some("vid1")),
            Some(LikeStatus::Like)
        );

        let dislike_json = json!({
            "likeButtonRenderer": {
                "target": { "videoId": "vid2" },
                "likeStatus": "DISLIKE"
            }
        });
        assert_eq!(
            parse_watch_like_status(&dislike_json, Some("vid2")),
            Some(LikeStatus::Dislike)
        );

        let indifferent_json = json!({
            "likeButtonRenderer": {
                "target": { "videoId": "vid3" },
                "likeStatus": "INDIFFERENT"
            }
        });
        assert_eq!(
            parse_watch_like_status(&indifferent_json, Some("vid3")),
            Some(LikeStatus::Indifferent)
        );
    }

    #[test]
    fn parses_watch_like_status_from_entity_and_menu_toggle() {
        let entity_json = json!({
            "frameworkUpdates": {
                "entityBatchUpdate": {
                    "mutations": [{
                        "payload": {
                            "likeStatusEntity": {
                                "likeStatus": "LIKE"
                            }
                        }
                    }]
                }
            }
        });
        assert_eq!(
            parse_watch_like_status(&entity_json, Some("vid4")),
            Some(LikeStatus::Like)
        );

        let menu_json = json!({
            "playlistPanelVideoRenderer": {
                "videoId": "vid5",
                "selected": true,
                "menu": {
                    "menuRenderer": {
                        "items": [{
                            "toggleMenuServiceItemRenderer": {
                                "isToggled": true,
                                "defaultIcon": { "iconType": "DISLIKE" },
                                "defaultServiceEndpoint": {
                                    "likeEndpoint": { "status": "DISLIKE" }
                                }
                            }
                        }]
                    }
                }
            }
        });
        assert_eq!(
            parse_watch_like_status(&menu_json, Some("vid5")),
            Some(LikeStatus::Dislike)
        );
    }

    #[test]
    fn parser_fuzz_corpus_handles_malformed_deep_and_extreme_json_without_panic() {
        let corpus = [
            json!(null),
            json!(true),
            json!(1234567890123456789_u64),
            json!(-99999999999999_i64),
            json!(""),
            json!("🦀🚀\u{0000}\u{FFFF}"),
            json!([]),
            json!({}),
            json!({"contents": null, "streamingData": {"adaptiveFormats": "wrong_type"}}),
            json!({"streamingData": {"adaptiveFormats": [{"mimeType": "audio/mp4", "bitrate": -1, "url": null}]}}),
            json!({"header": {"musicDetailHeaderRenderer": {"title": {"runs": []}}}}),
        ];

        for v in &corpus {
            let _ = parse_search_results(v);
            let _ = parse_home_shelves(v);
            let _ = parse_watch_next(v, Some("vid"));
            let _ = parse_account_info(v);
            let _ = parse_playlist_or_album("VL123", v);
            let _ = parse_lyrics(v);
            let _ = pick_audio_stream_candidates(v);
            let _ = parse_watch_like_status(v, Some("vid"));
        }

        // Deeply nested object (within serde_json recursion limit) must not panic.
        let mut deep = json!({"videoId": "deep_v"});
        for _ in 0..48 {
            deep = json!({ "contents": [deep] });
        }
        let _ = parse_search_results(&deep);
        let _ = parse_home_shelves(&deep);
        let _ = parse_watch_next(&deep, Some("vid"));
        let _ = parse_playlist_or_album("VL123", &deep);
    }
}
