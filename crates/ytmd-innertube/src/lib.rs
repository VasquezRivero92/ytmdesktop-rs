pub mod auth;
pub mod browser_login;
mod circuit;
pub mod downloads;
pub mod lyrics_client;
pub mod oauth;
pub mod parser;
pub mod sponsorblock;
pub mod types;

use crate::auth::build_auth_header;
use crate::oauth::{now_unix_secs, parse_iso8601_duration, refresh_oauth_token_at, OAuthState};
use crate::parser::{
    parse_account_info, parse_grid_shelves, parse_home_shelves, parse_lyrics,
    parse_playlist_or_album, parse_search_results, parse_watch_next, pick_audio_stream_candidates,
    pick_video_stream_candidates,
};
use crate::types::{AudioStreamInfo, InnerTubeClientKind};
use anyhow::{anyhow, Context, Result};
use reqwest::header::{
    HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN, REFERER, RETRY_AFTER,
    USER_AGENT,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{debug, warn};
use ytmd_core::{
    AccountInfo, AlbumOrPlaylistDetail, LibraryData, LikeStatus, OAuthTokens, PlayerQueueItem,
    SearchFilter, SearchResultItem, ShelfItem, ShelfSection, Thumbnail,
};

const INNERTUBE_BASE: &str = "https://music.youtube.com/youtubei/v1";
const YT_INNERTUBE_BASE: &str = "https://www.youtube.com/youtubei/v1";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const VISITOR_DATA_TTL: Duration = Duration::from_secs(30 * 60);
const VIEW_CACHE_TTL: Duration = Duration::from_secs(3 * 60);
const MAX_INNERTUBE_JSON_BYTES: usize = 8 * 1024 * 1024;

pub type TokenRefreshHook = Arc<dyn Fn(u64, OAuthTokens) + Send + Sync>;
type CachedShelves = Arc<RwLock<Option<(Vec<ShelfSection>, Instant)>>>;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("InnerTube {endpoint} temporarily paused, retry in {retry_after_secs}s")]
    CircuitOpen {
        endpoint: String,
        retry_after_secs: u64,
    },
    #[error("InnerTube {endpoint} unauthorized (HTTP {status})")]
    Unauthorized { endpoint: String, status: u16 },
    #[error("InnerTube {endpoint} rate-limited (HTTP 429, retry_after={retry_after_secs:?}s)")]
    RateLimited {
        endpoint: String,
        retry_after_secs: Option<u64>,
    },
    #[error(
        "InnerTube {endpoint} server error (HTTP {status}, retry_after={retry_after_secs:?}s)"
    )]
    ServerError {
        endpoint: String,
        status: u16,
        retry_after_secs: Option<u64>,
    },
    #[error("InnerTube {endpoint} returned HTTP {status}: {summary}")]
    HttpStatus {
        endpoint: String,
        status: u16,
        summary: String,
    },
    #[error("InnerTube {endpoint} response exceeded {limit_bytes} bytes")]
    ResponseTooLarge {
        endpoint: String,
        limit_bytes: usize,
    },
    #[error("InnerTube {endpoint} returned invalid JSON: {detail}")]
    InvalidJson { endpoint: String, detail: String },
    #[error("InnerTube {endpoint} network error: {detail}")]
    Network { endpoint: String, detail: String },
}

fn redact_sensitive(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for word in input.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        if let Some(prefix_idx) = word.find("://") {
            let after_scheme = &word[prefix_idx + 3..];
            if let Some(q_idx) = after_scheme.find('?') {
                out.push_str(&word[..prefix_idx + 3 + q_idx]);
                out.push_str("?<redacted>");
                continue;
            }
        }
        if word.starts_with("ya29.") || word.starts_with("1//") || word.len() > 160 {
            out.push_str("<redacted>");
        } else {
            out.push_str(word);
        }
    }
    out
}

fn is_idempotent_endpoint(endpoint: &str) -> bool {
    matches!(
        endpoint,
        "search" | "browse" | "next" | "player" | "visitor_id"
    )
}

fn parse_retry_after_secs(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

#[derive(Clone)]
pub struct InnerTubeClient {
    circuits: circuit::Circuits,
    http: reqwest::Client,
    cookie: Arc<RwLock<Option<String>>>,
    oauth: Arc<RwLock<Option<OAuthState>>>,
    auth_epoch: Arc<AtomicU64>,
    refresh_lock: Arc<tokio::sync::Mutex<()>>,
    oauth_token_url: Arc<String>,
    on_tokens_refreshed: Arc<RwLock<Option<TokenRefreshHook>>>,
    visitor_data: Arc<RwLock<Option<(String, Instant)>>>,
    next_stream: Arc<RwLock<Option<(String, AudioStreamInfo, Instant)>>>,
    home_cache: CachedShelves,
    explore_cache: CachedShelves,
    library_cache: Arc<RwLock<Option<(LibraryData, Instant)>>>,
}

impl InnerTubeClient {
    pub fn new(cookie: Option<String>) -> Result<Self> {
        Self::new_with_proxy(cookie, None)
    }

    pub fn new_with_proxy(cookie: Option<String>, proxy_url: Option<&str>) -> Result<Self> {
        let mut builder = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20));
        if let Some(proxy_str) = proxy_url.filter(|s| !s.trim().is_empty()) {
            if let Ok(proxy) = reqwest::Proxy::all(proxy_str.trim()) {
                builder = builder.proxy(proxy);
            }
        }
        let http = builder.build()?;
        Ok(Self {
            circuits: circuit::Circuits::default(),
            http,
            cookie: Arc::new(RwLock::new(cookie)),
            oauth: Arc::new(RwLock::new(None)),
            auth_epoch: Arc::new(AtomicU64::new(0)),
            refresh_lock: Arc::new(tokio::sync::Mutex::new(())),
            oauth_token_url: Arc::new(GOOGLE_TOKEN_URL.to_string()),
            on_tokens_refreshed: Arc::new(RwLock::new(None)),
            visitor_data: Arc::new(RwLock::new(None)),
            next_stream: Arc::default(),
            home_cache: Arc::new(RwLock::new(None)),
            explore_cache: Arc::new(RwLock::new(None)),
            library_cache: Arc::new(RwLock::new(None)),
        })
    }

    pub async fn set_token_refresh_hook(&self, hook: TokenRefreshHook) {
        *self.on_tokens_refreshed.write().await = Some(hook);
    }

    #[cfg(test)]
    pub(crate) fn with_oauth_token_url(mut self, url: String) -> Self {
        self.oauth_token_url = Arc::new(url);
        self
    }

    pub async fn remember_next(&self, id: String, stream: AudioStreamInfo) {
        *self.next_stream.write().await = Some((id, stream, Instant::now()));
    }
    pub async fn take_next(&self, id: &str) -> Option<AudioStreamInfo> {
        self.next_stream
            .write()
            .await
            .take()
            .filter(|(key, _, time)| key == id && time.elapsed().as_secs() < 180)
            .map(|(_, s, _)| s)
    }
    pub async fn clear_cache(&self) {
        *self.next_stream.write().await = None;
        *self.home_cache.write().await = None;
        *self.explore_cache.write().await = None;
        *self.library_cache.write().await = None;
    }

    pub async fn invalidate_visitor_data(&self) {
        *self.next_stream.write().await = None;
        *self.visitor_data.write().await = None;
    }

    pub fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn auth_epoch(&self) -> u64 {
        self.auth_epoch.load(Ordering::Acquire)
    }

    pub async fn set_cookie(&self, cookie: Option<String>) {
        self.auth_epoch.fetch_add(1, Ordering::AcqRel);
        *self.cookie.write().await = cookie;
        self.clear_cache().await;
    }

    pub async fn set_oauth_state(&self, state: Option<OAuthState>) {
        self.auth_epoch.fetch_add(1, Ordering::AcqRel);
        *self.oauth.write().await = state;
        self.clear_cache().await;
    }

    pub async fn clear_auth(&self) {
        self.auth_epoch.fetch_add(1, Ordering::AcqRel);
        *self.cookie.write().await = None;
        *self.oauth.write().await = None;
        self.clear_cache().await;
    }

    pub async fn has_auth(&self) -> bool {
        let has_oauth = self.oauth.read().await.is_some();
        if has_oauth {
            return true;
        }
        self.cookie
            .read()
            .await
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false)
    }

    pub async fn get_valid_access_token(&self) -> Result<Option<(String, Option<OAuthTokens>)>> {
        {
            let guard = self.oauth.read().await;
            let Some(ref st) = *guard else {
                return Ok(None);
            };
            if st.tokens.expires_at - now_unix_secs() >= 60 {
                return Ok(Some((st.tokens.access_token.clone(), None)));
            }
        }

        let _refresh_guard = self.refresh_lock.lock().await;
        let epoch = self.auth_epoch.load(Ordering::Acquire);
        let (client_id, client_secret, rt) = {
            let guard = self.oauth.read().await;
            let Some(ref st) = *guard else {
                return Ok(None);
            };
            if st.tokens.expires_at - now_unix_secs() >= 60 {
                return Ok(Some((st.tokens.access_token.clone(), None)));
            }
            let Some(ref rt) = st.tokens.refresh_token else {
                return Ok(Some((st.tokens.access_token.clone(), None)));
            };
            (st.client_id.clone(), st.client_secret.clone(), rt.clone())
        };

        let mut refreshed = refresh_oauth_token_at(
            &self.http,
            &self.oauth_token_url,
            &client_id,
            &client_secret,
            &rt,
        )
        .await?;

        {
            let mut guard = self.oauth.write().await;
            if self.auth_epoch.load(Ordering::Acquire) != epoch {
                return Ok(None);
            }
            let Some(ref mut st) = *guard else {
                return Ok(None);
            };
            if refreshed.refresh_token.is_none() {
                refreshed.refresh_token = st.tokens.refresh_token.clone();
            }
            st.tokens = refreshed.clone();
        }

        if let Some(hook) = self.on_tokens_refreshed.read().await.as_ref().cloned() {
            hook(epoch, refreshed.clone());
        }

        Ok(Some((refreshed.access_token.clone(), Some(refreshed))))
    }

    async fn get_visitor_data(&self, force_refresh: bool) -> Option<String> {
        if !force_refresh {
            if let Some((vd, fetched_at)) = self.visitor_data.read().await.as_ref() {
                if fetched_at.elapsed() < VISITOR_DATA_TTL {
                    return Some(vd.clone());
                }
            }
        }

        let body = json!({
            "context": {
                "client": {
                    "clientName": "WEB",
                    "clientVersion": "2.20250925.01.00",
                    "hl": "en",
                    "gl": "US"
                }
            }
        });
        let resp = self
            .http
            .post(format!("{YT_INNERTUBE_BASE}/visitor_id?prettyPrint=false"))
            .header(CONTENT_TYPE, "application/json")
            .json(&body)
            .send()
            .await
            .ok()?;

        let json: Value = resp.json().await.ok()?;
        let vd = json
            .get("responseContext")
            .and_then(|rc| rc.get("visitorData"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())?;

        *self.visitor_data.write().await = Some((vd.clone(), Instant::now()));
        Some(vd)
    }

    async fn build_headers_with_auth(
        &self,
        kind: InnerTubeClientKind,
        visitor_data: Option<&str>,
        include_auth: bool,
    ) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(USER_AGENT, HeaderValue::from_static(kind.user_agent()));
        headers.insert(
            "X-YouTube-Client-Name",
            HeaderValue::from_static(kind.client_name_header()),
        );
        headers.insert(
            "X-YouTube-Client-Version",
            HeaderValue::from_static(kind.client_version_header()),
        );

        if let Some(vd) = visitor_data {
            if let Ok(val) = HeaderValue::from_str(vd) {
                headers.insert("X-Goog-Visitor-Id", val);
            }
        }

        if include_auth {
            let mut attached_bearer = false;
            if kind != InnerTubeClientKind::WebRemix {
                if let Ok(Some((token, _))) = self.get_valid_access_token().await {
                    if let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}")) {
                        headers.insert(AUTHORIZATION, val);
                        attached_bearer = true;
                    }
                }
            }

            if kind == InnerTubeClientKind::WebRemix {
                headers.insert(
                    ORIGIN,
                    HeaderValue::from_static("https://music.youtube.com"),
                );
                headers.insert(
                    REFERER,
                    HeaderValue::from_static("https://music.youtube.com/"),
                );
            }

            if !attached_bearer {
                if let Some(cookie) = self.cookie.read().await.as_deref() {
                    if !cookie.trim().is_empty() {
                        headers.insert(
                            "X-Origin",
                            HeaderValue::from_static("https://music.youtube.com"),
                        );
                        headers.insert("X-Goog-AuthUser", HeaderValue::from_static("0"));
                        if let Ok(val) = HeaderValue::from_str(cookie) {
                            headers.insert(COOKIE, val);
                        }
                        if let Some(auth) = build_auth_header(cookie) {
                            if let Ok(val) = HeaderValue::from_str(&auth) {
                                headers.insert(AUTHORIZATION, val);
                            }
                        }
                    }
                }
            }
        }

        headers
    }

    async fn post_innertube(
        &self,
        base: &str,
        endpoint: &str,
        kind: InnerTubeClientKind,
        body: Value,
    ) -> Result<Value> {
        self.post_innertube_with_auth(
            base,
            endpoint,
            kind,
            body,
            kind == InnerTubeClientKind::WebRemix,
        )
        .await
    }

    async fn post_innertube_with_auth(
        &self,
        base: &str,
        endpoint: &str,
        kind: InnerTubeClientKind,
        body: Value,
        include_auth: bool,
    ) -> Result<Value> {
        let permit = self.circuits.enter(base, endpoint, Instant::now())?;
        let result = self
            .send_innertube(base, endpoint, kind, body, include_auth)
            .await;
        permit.finish(
            result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<ApiError>()),
            Instant::now(),
        );
        result
    }

    async fn send_innertube(
        &self,
        base: &str,
        endpoint: &str,
        kind: InnerTubeClientKind,
        mut body: Value,
        include_auth: bool,
    ) -> Result<Value> {
        let visitor_data = if kind != InnerTubeClientKind::WebRemix {
            self.get_visitor_data(false).await
        } else {
            None
        };

        let mut context = kind.context();
        if let Some(ref vd) = visitor_data {
            if let Some(client_obj) = context.get_mut("client").and_then(|c| c.as_object_mut()) {
                client_obj.insert("visitorData".to_string(), json!(vd));
            }
        }

        if let Some(obj) = body.as_object_mut() {
            obj.insert("context".to_string(), context);
        }
        let url = format!("{base}/{endpoint}?prettyPrint=false");
        let max_attempts = if is_idempotent_endpoint(endpoint) {
            3
        } else {
            1
        };
        let mut last_err: Option<ApiError> = None;
        for attempt in 0..max_attempts {
            if attempt > 0 {
                let base_ms = 250u64 * (1u64 << (attempt - 1));
                let jitter_ms = rand::random::<u64>() % 120;
                let delay = match &last_err {
                    Some(
                        ApiError::RateLimited {
                            retry_after_secs: Some(s),
                            ..
                        }
                        | ApiError::ServerError {
                            retry_after_secs: Some(s),
                            ..
                        },
                    ) => Duration::from_secs((*s).min(5)),
                    _ => Duration::from_millis(base_ms + jitter_ms),
                };
                tokio::time::sleep(delay).await;
            }

            let headers = self
                .build_headers_with_auth(kind, visitor_data.as_deref(), include_auth)
                .await;
            let resp = match self
                .http
                .post(&url)
                .headers(headers)
                .json(&body)
                .send()
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    let err = ApiError::Network {
                        endpoint: endpoint.to_string(),
                        detail: redact_sensitive(&e.without_url().to_string()),
                    };
                    last_err = Some(err);
                    continue;
                }
            };

            let status = resp.status();
            let status_code = status.as_u16();
            let retry_after_secs = parse_retry_after_secs(resp.headers());

            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(ApiError::Unauthorized {
                    endpoint: endpoint.to_string(),
                    status: status_code,
                }
                .into());
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                last_err = Some(ApiError::RateLimited {
                    endpoint: endpoint.to_string(),
                    retry_after_secs,
                });
                if retry_after_secs.is_some_and(|s| s > 5) {
                    break;
                }
                continue;
            }
            if status.is_server_error() {
                last_err = Some(ApiError::ServerError {
                    endpoint: endpoint.to_string(),
                    status: status_code,
                    retry_after_secs,
                });
                if retry_after_secs.is_some_and(|s| s > 5) {
                    break;
                }
                continue;
            }

            if let Some(cl) = resp.content_length() {
                if cl > MAX_INNERTUBE_JSON_BYTES as u64 {
                    return Err(ApiError::ResponseTooLarge {
                        endpoint: endpoint.to_string(),
                        limit_bytes: MAX_INNERTUBE_JSON_BYTES,
                    }
                    .into());
                }
            }

            let mut resp = resp;
            let mut bytes = Vec::new();
            while let Some(chunk) = resp.chunk().await.map_err(|e| ApiError::Network {
                endpoint: endpoint.to_string(),
                detail: redact_sensitive(&e.without_url().to_string()),
            })? {
                if chunk.len() > MAX_INNERTUBE_JSON_BYTES - bytes.len() {
                    return Err(ApiError::ResponseTooLarge {
                        endpoint: endpoint.to_string(),
                        limit_bytes: MAX_INNERTUBE_JSON_BYTES,
                    }
                    .into());
                }
                bytes.extend_from_slice(&chunk);
            }

            if !status.is_success() {
                let preview = String::from_utf8_lossy(&bytes[..bytes.len().min(160)]);
                return Err(ApiError::HttpStatus {
                    endpoint: endpoint.to_string(),
                    status: status_code,
                    summary: redact_sensitive(&preview),
                }
                .into());
            }

            let json: Value =
                serde_json::from_slice(&bytes).map_err(|e| ApiError::InvalidJson {
                    endpoint: endpoint.to_string(),
                    detail: e.to_string(),
                })?;
            return Ok(json);
        }

        Err(last_err
            .unwrap_or_else(|| ApiError::Network {
                endpoint: endpoint.to_string(),
                detail: "unknown error".to_string(),
            })
            .into())
    }

    pub async fn search(&self, query: &str, filter: SearchFilter) -> Result<Vec<SearchResultItem>> {
        let mut body = json!({ "query": query });
        if let Some(params) = filter.innertube_params() {
            body["params"] = json!(params);
        }
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "search",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        Ok(parse_search_results(&resp))
    }

    pub async fn get_home(&self) -> Result<Vec<ShelfSection>> {
        if let Some((cached, fetched_at)) = self.home_cache.read().await.as_ref() {
            if fetched_at.elapsed() < VIEW_CACHE_TTL {
                return Ok(cached.clone());
            }
        }
        let body = json!({ "browseId": "FEmusic_home" });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        let shelves = parse_home_shelves(&resp);
        if !shelves.is_empty() {
            *self.home_cache.write().await = Some((shelves.clone(), Instant::now()));
        }
        Ok(shelves)
    }

    pub async fn get_explore(&self) -> Result<Vec<ShelfSection>> {
        if let Some((cached, fetched_at)) = self.explore_cache.read().await.as_ref() {
            if fetched_at.elapsed() < VIEW_CACHE_TTL {
                return Ok(cached.clone());
            }
        }
        let body = json!({ "browseId": "FEmusic_explore" });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        let shelves = parse_home_shelves(&resp);
        if !shelves.is_empty() {
            *self.explore_cache.write().await = Some((shelves.clone(), Instant::now()));
        }
        Ok(shelves)
    }

    pub async fn get_library_playlists(&self) -> Result<Vec<ShelfSection>> {
        let body = json!({ "browseId": "FEmusic_liked_playlists" });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        let mut sections = parse_grid_shelves(&resp, "Tus Playlists");
        sections.extend(parse_home_shelves(&resp));
        Ok(sections)
    }

    pub async fn get_account_info(&self) -> Result<Option<AccountInfo>> {
        if let Some((token, _)) = self.get_valid_access_token().await? {
            let resp: Value = self
                .http
                .get("https://www.googleapis.com/youtube/v3/channels?part=snippet&mine=true")
                .bearer_auth(&token)
                .send()
                .await?
                .json()
                .await?;
            let mut name: Option<String> = None;
            let mut handle: Option<String> = None;
            let mut avatar_url: Option<String> = None;

            if let Some(item) = resp
                .get("items")
                .and_then(|i| i.as_array())
                .and_then(|a| a.first())
            {
                let snippet = item.get("snippet");
                name = snippet
                    .and_then(|s| s.get("title"))
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
                    .filter(|s| !s.trim().is_empty());
                handle = snippet
                    .and_then(|s| s.get("customUrl"))
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string());
                avatar_url = snippet
                    .and_then(|s| s.get("thumbnails"))
                    .and_then(|t| t.get("default"))
                    .and_then(|d| d.get("url"))
                    .and_then(|u| u.as_str())
                    .map(|s| s.to_string());
            }

            if name.is_none() || avatar_url.is_none() {
                if let Ok(ui_resp) = self
                    .http
                    .get("https://www.googleapis.com/oauth2/v3/userinfo")
                    .bearer_auth(&token)
                    .send()
                    .await
                {
                    if let Ok(ui_json) = ui_resp.json::<Value>().await {
                        if name.is_none() {
                            name = ui_json
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string())
                                .filter(|s| !s.trim().is_empty());
                        }
                        if avatar_url.is_none() {
                            avatar_url = ui_json
                                .get("picture")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                        }
                    }
                }
            }

            return Ok(Some(AccountInfo {
                name: name.unwrap_or_else(|| "Cuenta Google".to_string()),
                handle,
                avatar_url,
            }));
        }

        let has_cookie = self
            .cookie
            .read()
            .await
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false);
        if !has_cookie {
            return Ok(None);
        }
        let body = json!({});
        let mut parsed = match self
            .post_innertube(
                INNERTUBE_BASE,
                "account/account_menu",
                InnerTubeClientKind::WebRemix,
                body.clone(),
            )
            .await
        {
            Ok(resp) => parse_account_info(&resp),
            Err(_) => None,
        };

        if parsed.as_ref().is_none_or(|a| a.avatar_url.is_none()) {
            if let Ok(yt_resp) = self
                .post_innertube(
                    YT_INNERTUBE_BASE,
                    "account/account_menu",
                    InnerTubeClientKind::Web,
                    body,
                )
                .await
            {
                if let Some(yt_acc) = parse_account_info(&yt_resp) {
                    match parsed {
                        Some(ref mut existing) => {
                            if existing.avatar_url.is_none() {
                                existing.avatar_url = yt_acc.avatar_url;
                            }
                            if existing.handle.is_none() {
                                existing.handle = yt_acc.handle;
                            }
                        }
                        None => parsed = Some(yt_acc),
                    }
                }
            }
        }

        Ok(parsed)
    }

    pub async fn get_library_full(&self) -> Result<LibraryData> {
        if let Some((cached, fetched_at)) = self.library_cache.read().await.as_ref() {
            if fetched_at.elapsed() < VIEW_CACHE_TTL {
                return Ok(cached.clone());
            }
        }
        let data = self.fetch_library_full_uncached().await?;
        *self.library_cache.write().await = Some((data.clone(), Instant::now()));
        Ok(data)
    }

    async fn fetch_library_full_uncached(&self) -> Result<LibraryData> {
        if let Some((token, _)) = self.get_valid_access_token().await? {
            let (pl_resp, liked_resp) = tokio::join!(
                self.http
                    .get("https://www.googleapis.com/youtube/v3/playlists?part=snippet,contentDetails&mine=true&maxResults=50")
                    .bearer_auth(&token)
                    .send(),
                self.http
                    .get("https://www.googleapis.com/youtube/v3/videos?part=snippet,contentDetails&myRating=like&maxResults=50")
                    .bearer_auth(&token)
                    .send(),
            );

            let mut playlists = Vec::new();
            if let Ok(r) = pl_resp {
                if let Ok(json) = r.json::<Value>().await {
                    let mut items = Vec::new();
                    if let Some(arr) = json.get("items").and_then(|i| i.as_array()) {
                        for p in arr {
                            let Some(pid) = p.get("id").and_then(|v| v.as_str()) else {
                                continue;
                            };
                            let title = p
                                .get("snippet")
                                .and_then(|s| s.get("title"))
                                .and_then(|t| t.as_str())
                                .unwrap_or("Playlist")
                                .to_string();
                            let count = p
                                .get("contentDetails")
                                .and_then(|c| c.get("itemCount"))
                                .and_then(|n| n.as_u64())
                                .unwrap_or(0);
                            let thumb_url = p
                                .get("snippet")
                                .and_then(|s| s.get("thumbnails"))
                                .and_then(|t| t.get("medium").or_else(|| t.get("default")))
                                .and_then(|m| m.get("url"))
                                .and_then(|u| u.as_str())
                                .map(|s| s.to_string());
                            let thumbnails = thumb_url
                                .map(|url| {
                                    vec![Thumbnail {
                                        url,
                                        width: 320,
                                        height: 180,
                                    }]
                                })
                                .unwrap_or_default();
                            items.push(ShelfItem {
                                title,
                                subtitle: format!("{count} elementos"),
                                video_id: None,
                                browse_id: Some(format!("VL{pid}")),
                                playlist_id: Some(pid.to_string()),
                                thumbnails,
                            });
                        }
                    }
                    if !items.is_empty() {
                        playlists.push(ShelfSection {
                            title: "Tus Playlists (Google OAuth)".to_string(),
                            items,
                        });
                    }
                }
            }

            let mut liked_songs = Vec::new();
            if let Ok(r) = liked_resp {
                if let Ok(json) = r.json::<Value>().await {
                    if let Some(arr) = json.get("items").and_then(|i| i.as_array()) {
                        for v in arr {
                            let Some(vid) = v.get("id").and_then(|id| id.as_str()) else {
                                continue;
                            };
                            let snippet = v.get("snippet");
                            let title = snippet
                                .and_then(|s| s.get("title"))
                                .and_then(|t| t.as_str())
                                .unwrap_or("Sin título")
                                .to_string();
                            let author = snippet
                                .and_then(|s| s.get("channelTitle"))
                                .and_then(|t| t.as_str())
                                .unwrap_or("Artista")
                                .to_string();
                            let iso_dur = v
                                .get("contentDetails")
                                .and_then(|c| c.get("duration"))
                                .and_then(|d| d.as_str())
                                .unwrap_or("");
                            let duration_seconds = parse_iso8601_duration(iso_dur);
                            let thumb_url = snippet
                                .and_then(|s| s.get("thumbnails"))
                                .and_then(|t| t.get("medium").or_else(|| t.get("default")))
                                .and_then(|m| m.get("url"))
                                .and_then(|u| u.as_str())
                                .map(|s| s.to_string());
                            let thumbnails = thumb_url
                                .map(|url| {
                                    vec![Thumbnail {
                                        url,
                                        width: 320,
                                        height: 180,
                                    }]
                                })
                                .unwrap_or_default();
                            liked_songs.push(PlayerQueueItem {
                                thumbnails,
                                title,
                                author,
                                duration: format!(
                                    "{}:{:02}",
                                    duration_seconds / 60,
                                    duration_seconds % 60
                                ),
                                duration_seconds,
                                selected: false,
                                video_id: vid.to_string(),
                                album: None,
                                album_id: None,
                                channel_id: None,
                                counterparts: None,
                            });
                        }
                    }
                }
            }

            return Ok(LibraryData {
                playlists,
                liked_songs,
                history: Vec::new(),
            });
        }

        let (playlists_res, albums_res, liked_res, liked_alt_res, history_res) = tokio::join!(
            self.get_library_playlists(),
            self.get_browse_shelves("FEmusic_liked_albums", "Álbumes guardados"),
            self.get_browse("VLLM"),
            self.get_browse("FEmusic_liked_videos"),
            self.get_browse("FEmusic_history"),
        );

        let mut playlists = playlists_res.unwrap_or_default();
        if let Ok(albums) = albums_res {
            playlists.extend(albums);
        }
        let mut liked_songs = liked_res.map(|d| d.tracks).unwrap_or_default();
        if liked_songs.is_empty() {
            liked_songs = liked_alt_res.map(|d| d.tracks).unwrap_or_default();
        }
        let history = history_res.map(|d| d.tracks).unwrap_or_default();

        Ok(LibraryData {
            playlists,
            liked_songs,
            history,
        })
    }

    async fn get_browse_shelves(
        &self,
        browse_id: &str,
        fallback_title: &str,
    ) -> Result<Vec<ShelfSection>> {
        let body = json!({ "browseId": browse_id });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        let mut sections = parse_grid_shelves(&resp, fallback_title);
        sections.extend(parse_home_shelves(&resp));
        Ok(sections)
    }

    pub async fn get_browse(&self, browse_id: &str) -> Result<AlbumOrPlaylistDetail> {
        let body = json!({ "browseId": browse_id });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        Ok(parse_playlist_or_album(browse_id, &resp))
    }

    pub async fn get_watch_queue(
        &self,
        video_id: Option<&str>,
        playlist_id: Option<&str>,
    ) -> Result<(Vec<PlayerQueueItem>, Option<String>, Option<LikeStatus>)> {
        let mut body = json!({ "enablePersistentPlaylistPanel": true, "isAudioOnly": true });
        if let Some(vid) = video_id {
            body["videoId"] = json!(vid);
        }
        if let Some(pid) = playlist_id {
            let normalized_pid = pid.strip_prefix("VL").unwrap_or(pid);
            if !normalized_pid.is_empty() {
                body["playlistId"] = json!(normalized_pid);
            }
        }
        let resp = self
            .post_innertube(INNERTUBE_BASE, "next", InnerTubeClientKind::WebRemix, body)
            .await?;
        let (queue, lyrics_id, mut like_status) = parse_watch_next(&resp, video_id);

        if like_status.is_none() {
            if let (Some(vid), Some((token, _))) = (video_id, self.get_valid_access_token().await?)
            {
                let url =
                    format!("https://www.googleapis.com/youtube/v3/videos/getRating?id={vid}");
                if let Ok(r) = self.http.get(&url).bearer_auth(&token).send().await {
                    if r.status().is_success() {
                        if let Ok(v) = r.json::<Value>().await {
                            if let Some(rating) = v
                                .get("items")
                                .and_then(|arr| arr.as_array())
                                .and_then(|arr| arr.first())
                                .and_then(|item| item.get("rating"))
                                .and_then(|s| s.as_str())
                            {
                                like_status = match rating.to_ascii_lowercase().as_str() {
                                    "like" => Some(LikeStatus::Like),
                                    "dislike" => Some(LikeStatus::Dislike),
                                    "none" => Some(LikeStatus::Indifferent),
                                    _ => None,
                                };
                            }
                        }
                    }
                }
            }
        }

        Ok((queue, lyrics_id, like_status))
    }

    pub async fn get_lyrics(&self, browse_id: &str) -> Result<Option<String>> {
        let body = json!({ "browseId": browse_id });
        let resp = self
            .post_innertube(
                INNERTUBE_BASE,
                "browse",
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        Ok(parse_lyrics(&resp))
    }

    pub async fn rate_video(&self, video_id: &str, status: LikeStatus) -> Result<()> {
        if let Some((token, _)) = self.get_valid_access_token().await? {
            let rating = match status {
                LikeStatus::Like => "like",
                LikeStatus::Dislike => "dislike",
                LikeStatus::Indifferent | LikeStatus::Unknown => "none",
            };
            let url = format!(
                "https://www.googleapis.com/youtube/v3/videos/rate?id={video_id}&rating={rating}"
            );
            let resp = self.http.post(&url).bearer_auth(&token).send().await?;
            if !resp.status().is_success() {
                return Err(anyhow!("YouTube Data API rate failed: {}", resp.status()));
            }
            return Ok(());
        }

        let has_cookie = self
            .cookie
            .read()
            .await
            .as_deref()
            .map(|c| !c.trim().is_empty())
            .unwrap_or(false);
        if !has_cookie {
            return Err(anyhow!(
                "Inicia sesión en YouTube Music para dar Me gusta / No me gusta"
            ));
        }

        let endpoint = match status {
            LikeStatus::Like => "like/like",
            LikeStatus::Dislike => "like/dislike",
            LikeStatus::Indifferent | LikeStatus::Unknown => "like/removelike",
        };
        let body = json!({
            "target": {
                "videoId": video_id
            }
        });
        let _ = self
            .post_innertube(
                INNERTUBE_BASE,
                endpoint,
                InnerTubeClientKind::WebRemix,
                body,
            )
            .await?;
        Ok(())
    }

    async fn probe_stream_past_1mb(&self, stream: &AudioStreamInfo) -> bool {
        let probe_offset = match stream.content_length {
            Some(len) if len > 2048 => len.saturating_sub(1024),
            Some(_) => 0,
            None => 1_500_000,
        };
        let range_header = format!("bytes={probe_offset}-{}", probe_offset + 511);
        let resp = self
            .http
            .get(&stream.url)
            .header(USER_AGENT, &stream.user_agent)
            .header("Range", range_header)
            .send()
            .await;
        match resp {
            Ok(r) => {
                let status = r.status();
                status == reqwest::StatusCode::OK
                    || status == reqwest::StatusCode::PARTIAL_CONTENT
                    || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
            }
            Err(_) => false,
        }
    }

    async fn probe_video_stream(&self, url: &str, user_agent: &str) -> bool {
        // Probe past the ~1MB mark (just like audio) so YouTube streams that
        // return 200 at byte 0 but 403 on seek/mid-stream are rejected early.
        let resp = self
            .http
            .get(url)
            .header(USER_AGENT, user_agent)
            .header("Range", "bytes=1500000-1500511")
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await;
        match resp {
            Ok(r) => {
                let status = r.status();
                status == reqwest::StatusCode::OK
                    || status == reqwest::StatusCode::PARTIAL_CONTENT
                    || status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE
            }
            Err(_) => false,
        }
    }

    pub async fn resolve_video_stream(&self, video_id: &str) -> Result<(String, String)> {
        let mut fallback: Option<(String, String)> = None;
        let signed_in = self.has_auth().await;
        let mut attempts: Vec<(InnerTubeClientKind, bool)> = Vec::new();
        if signed_in {
            attempts.push((InnerTubeClientKind::VisionOs, true));
            attempts.push((InnerTubeClientKind::Android, true));
            attempts.push((InnerTubeClientKind::Ios, true));
        }
        attempts.extend([
            (InnerTubeClientKind::VisionOs, false),
            (InnerTubeClientKind::AndroidVr, false),
            (InnerTubeClientKind::Android, false),
            (InnerTubeClientKind::Ios, false),
        ]);

        for (kind, use_auth) in attempts {
            let body = json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true
            });
            let Ok(mut resp) = self
                .post_innertube_with_auth(YT_INNERTUBE_BASE, "player", kind, body.clone(), use_auth)
                .await
            else {
                continue;
            };
            let mut candidates = pick_video_stream_candidates(&resp);
            if candidates.is_empty() && kind == InnerTubeClientKind::VisionOs && !use_auth {
                let status = resp
                    .get("playabilityStatus")
                    .and_then(|p| p.get("status"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if status == "UNPLAYABLE" || status == "LOGIN_REQUIRED" {
                    let _ = self.get_visitor_data(true).await;
                    if let Ok(retry_resp) = self
                        .post_innertube_with_auth(YT_INNERTUBE_BASE, "player", kind, body, false)
                        .await
                    {
                        resp = retry_resp;
                        candidates = pick_video_stream_candidates(&resp);
                    }
                }
            }
            let ua = kind.user_agent().to_string();
            for url in candidates {
                if fallback.is_none() {
                    fallback = Some((url.clone(), ua.clone()));
                }
                if self.probe_video_stream(&url, &ua).await {
                    return Ok((url, ua));
                }
            }
        }
        fallback.ok_or_else(|| anyhow!("Video no disponible para esta pista"))
    }

    pub async fn resolve_audio_stream(&self, video_id: &str) -> Result<AudioStreamInfo> {
        let mut fallback: Option<AudioStreamInfo> = None;
        let mut best_verified_audio: Option<AudioStreamInfo> = None;
        let mut best_verified_muxed: Option<AudioStreamInfo> = None;

        // Automatic quality strategy:
        // - When signed in (cookie or OAuth), try authenticated player requests first so
        //   paid/Premium accounts receive high-bitrate streams (e.g. itag 141 AAC 256 kbps).
        // - Free accounts or rejected/ciphered auth responses seamlessly fall back to the
        //   best unauthenticated adaptive audio stream (e.g. itag 140 AAC 128 kbps).
        let signed_in = self.has_auth().await;
        let mut attempts: Vec<(InnerTubeClientKind, &'static str, bool)> = Vec::new();
        if signed_in {
            attempts.push((InnerTubeClientKind::VisionOs, YT_INNERTUBE_BASE, true));
            attempts.push((InnerTubeClientKind::Android, YT_INNERTUBE_BASE, true));
            attempts.push((InnerTubeClientKind::Ios, YT_INNERTUBE_BASE, true));
            attempts.push((InnerTubeClientKind::WebRemix, INNERTUBE_BASE, true));
        }
        attempts.extend([
            (InnerTubeClientKind::VisionOs, YT_INNERTUBE_BASE, false),
            (InnerTubeClientKind::AndroidVr, YT_INNERTUBE_BASE, false),
            (InnerTubeClientKind::Android, YT_INNERTUBE_BASE, false),
            (InnerTubeClientKind::Ios, YT_INNERTUBE_BASE, false),
        ]);

        for (kind, base, use_auth) in attempts {
            let body = json!({
                "videoId": video_id,
                "contentCheckOk": true,
                "racyCheckOk": true
            });
            let mut resp = match self
                .post_innertube_with_auth(base, "player", kind, body.clone(), use_auth)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    warn!(?kind, use_auth, video_id, error = %e, "InnerTube player call failed");
                    continue;
                }
            };

            let mut candidates = pick_audio_stream_candidates(&resp);
            if candidates.is_empty() && kind == InnerTubeClientKind::VisionOs && !use_auth {
                let status = resp
                    .get("playabilityStatus")
                    .and_then(|p| p.get("status"))
                    .and_then(|s| s.as_str())
                    .unwrap_or("");
                if status == "UNPLAYABLE" || status == "LOGIN_REQUIRED" {
                    debug!(
                        ?kind,
                        video_id, status, "Refreshing visitorData and retrying VisionOs"
                    );
                    let _ = self.get_visitor_data(true).await;
                    if let Ok(retry_resp) = self
                        .post_innertube_with_auth(base, "player", kind, body, false)
                        .await
                    {
                        resp = retry_resp;
                        candidates = pick_audio_stream_candidates(&resp);
                    }
                }
            }

            if candidates.is_empty() {
                debug!(
                    ?kind,
                    use_auth, video_id, "InnerTube player response had no direct audio stream"
                );
                continue;
            }
            for mut stream in candidates {
                stream.user_agent = kind.user_agent().to_string();
                let is_adaptive_audio = stream.mime_type.starts_with("audio/");
                if fallback.is_none()
                    || (is_adaptive_audio
                        && !fallback
                            .as_ref()
                            .map(|f| f.mime_type.starts_with("audio/"))
                            .unwrap_or(false))
                {
                    fallback = Some(stream.clone());
                }
                if self.probe_stream_past_1mb(&stream).await {
                    if is_adaptive_audio {
                        let bitrate_kbps = stream.bitrate / 1000;
                        // Premium 256 kbps (or higher): return immediately!
                        if stream.bitrate >= 200_000 {
                            debug!(
                                ?kind,
                                use_auth,
                                video_id,
                                mime = %stream.mime_type,
                                bitrate_kbps,
                                "Resolved verified Premium/high-bitrate audio stream"
                            );
                            return Ok(stream);
                        }
                        // If signed out, we can't get 256 kbps, so return the best free audio stream right away.
                        if !signed_in {
                            debug!(
                                ?kind,
                                video_id,
                                mime = %stream.mime_type,
                                bitrate_kbps,
                                "Resolved verified free-tier audio stream"
                            );
                            return Ok(stream);
                        }
                        // Signed in: keep the highest-bitrate verified audio stream while checking
                        // if another authenticated client exposes a higher tier (e.g. 256 kbps).
                        let replace = best_verified_audio
                            .as_ref()
                            .map(|b| stream.bitrate > b.bitrate)
                            .unwrap_or(true);
                        if replace {
                            best_verified_audio = Some(stream);
                        }
                        // Once we are already past authenticated attempts and have a verified audio stream, stop.
                        if !use_auth {
                            if let Some(chosen) = best_verified_audio {
                                debug!(
                                    ?kind,
                                    video_id,
                                    mime = %chosen.mime_type,
                                    bitrate_kbps = chosen.bitrate / 1000,
                                    "Resolved best available verified audio stream"
                                );
                                return Ok(chosen);
                            }
                        }
                        // Only check the highest valid adaptive candidate per client attempt.
                        break;
                    } else if best_verified_muxed.is_none() {
                        best_verified_muxed = Some(stream);
                    }
                } else {
                    warn!(
                        ?kind,
                        use_auth,
                        video_id,
                        mime = %stream.mime_type,
                        bitrate_kbps = stream.bitrate / 1000,
                        "Candidate stream failed >1MB probe (likely 403 cutoff); trying next candidate"
                    );
                }
            }
        }

        if let Some(stream) = best_verified_audio {
            debug!(
                video_id,
                mime = %stream.mime_type,
                bitrate_kbps = stream.bitrate / 1000,
                "Returning best verified adaptive audio stream"
            );
            return Ok(stream);
        }

        if let Some(stream) = best_verified_muxed {
            warn!(
                video_id,
                mime = %stream.mime_type,
                bitrate_kbps = stream.bitrate / 1000,
                "Falling back to verified muxed video/audio stream"
            );
            return Ok(stream);
        }

        // Last-chance VisionOs retry with a freshly fetched visitorData before giving up
        // on direct InnerTube streams (helps when cached visitorData gets rate-limited/403).
        debug!(
            video_id,
            "All initial probes failed; refreshing visitorData for final VisionOs retry"
        );
        let _ = self.get_visitor_data(true).await;
        let retry_body = json!({
            "videoId": video_id,
            "contentCheckOk": true,
            "racyCheckOk": true
        });
        if let Ok(retry_resp) = self
            .post_innertube_with_auth(
                YT_INNERTUBE_BASE,
                "player",
                InnerTubeClientKind::VisionOs,
                retry_body,
                false,
            )
            .await
        {
            for mut stream in pick_audio_stream_candidates(&retry_resp) {
                stream.user_agent = InnerTubeClientKind::VisionOs.user_agent().to_string();
                if self.probe_stream_past_1mb(&stream).await {
                    debug!(
                        video_id,
                        mime = %stream.mime_type,
                        bitrate_kbps = stream.bitrate / 1000,
                        "Final VisionOs retry with fresh visitorData succeeded"
                    );
                    return Ok(stream);
                }
            }
        }

        // Optional fallback to yt-dlp if installed on PATH
        match self.resolve_via_yt_dlp(video_id).await {
            Ok(stream) => Ok(stream),
            Err(e) => {
                if let Some(stream) = fallback {
                    warn!(
                        video_id,
                        "Returning unverified fallback stream after >1MB probe and yt-dlp failed"
                    );
                    Ok(stream)
                } else {
                    Err(e)
                }
            }
        }
    }

    async fn resolve_via_yt_dlp(&self, video_id: &str) -> Result<AudioStreamInfo> {
        let url_arg = format!("https://music.youtube.com/watch?v={video_id}");
        let output = tokio::process::Command::new("yt-dlp")
            .args([
                "-f",
                "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]/bestaudio",
                "-j",
                "--no-playlist",
                &url_arg,
            ])
            .output()
            .await
            .context("Failed to execute yt-dlp fallback (and InnerTube direct stream failed)")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow!("yt-dlp fallback failed: {stderr}"));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let parsed: Value =
            serde_json::from_str(stdout.trim()).context("Failed to parse yt-dlp JSON output")?;

        let stream_url = parsed
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if stream_url.is_empty() {
            return Err(anyhow!("yt-dlp returned empty stream URL"));
        }

        let user_agent = parsed
            .get("http_headers")
            .and_then(|h| h.get("User-Agent"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| InnerTubeClientKind::AndroidVr.user_agent())
            .to_string();

        let ext = parsed.get("ext").and_then(|v| v.as_str()).unwrap_or("m4a");
        let mime_type = match ext {
            "webm" => "audio/webm".to_string(),
            "mp3" => "audio/mpeg".to_string(),
            "ogg" | "opus" => "audio/ogg".to_string(),
            _ => "audio/mp4".to_string(),
        };

        let content_length = parsed
            .get("filesize")
            .or_else(|| parsed.get("filesize_approx"))
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0);

        let bitrate = parsed
            .get("abr")
            .or_else(|| parsed.get("tbr"))
            .and_then(|v| v.as_f64())
            .map(|kbps| (kbps * 1000.0) as u64)
            .filter(|&b| b > 0)
            .unwrap_or(128_000);

        Ok(AudioStreamInfo {
            url: stream_url,
            mime_type,
            user_agent,
            bitrate,
            content_length,
            duration_seconds: parsed.get("duration").and_then(|v| v.as_u64()).unwrap_or(0),
            title: parsed
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            author: parsed
                .get("uploader")
                .or_else(|| parsed.get("artist"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            channel_id: parsed
                .get("channel_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            thumbnails: Vec::new(),
        })
    }
}

#[cfg(test)]
mod prefetch_tests {
    use super::*;
    #[tokio::test]
    async fn prepared_stream_is_one_shot_and_expires() {
        let client = InnerTubeClient::new(None).unwrap();
        let stream = AudioStreamInfo {
            url: String::new(),
            mime_type: String::new(),
            user_agent: String::new(),
            bitrate: 0,
            content_length: None,
            duration_seconds: 0,
            title: String::new(),
            author: String::new(),
            channel_id: String::new(),
            thumbnails: vec![],
        };
        client.remember_next("a".into(), stream.clone()).await;
        assert!(client.take_next("a").await.is_some());
        assert!(client.take_next("a").await.is_none());
        client.remember_next("a".into(), stream.clone()).await;
        assert!(client.take_next("b").await.is_none());
        client.remember_next("a".into(), stream.clone()).await;
        client.clear_cache().await;
        assert!(client.take_next("a").await.is_none());
        *client.next_stream.write().await = Some((
            "a".into(),
            stream,
            Instant::now() - Duration::from_secs(181),
        ));
        assert!(client.take_next("a").await.is_none());
    }

    #[tokio::test]
    async fn oauth_refresh_single_flight_coalesces_20_concurrent_requests() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicU64::new(0));
        let hits_srv = hits.clone();

        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let hits_srv = hits_srv.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    tokio::time::sleep(Duration::from_millis(30)).await;
                    let n = hits_srv.fetch_add(1, Ordering::AcqRel) + 1;
                    let body = format!(r#"{{"access_token":"fresh_tok_{n}","expires_in":3600}}"#);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let client = InnerTubeClient::new(None)
            .unwrap()
            .with_oauth_token_url(format!("http://{addr}/token"));
        let hook_calls = Arc::new(AtomicU64::new(0));
        let hook_calls_c = hook_calls.clone();
        client
            .set_token_refresh_hook(Arc::new(move |epoch, tokens| {
                assert_eq!(epoch, 1);
                assert_eq!(tokens.access_token, "fresh_tok_1");
                assert_eq!(tokens.refresh_token.as_deref(), Some("rt_keep"));
                hook_calls_c.fetch_add(1, Ordering::AcqRel);
            }))
            .await;
        client
            .set_oauth_state(Some(OAuthState {
                client_id: "cid".into(),
                client_secret: String::new(),
                tokens: OAuthTokens {
                    access_token: "stale".into(),
                    refresh_token: Some("rt_keep".into()),
                    expires_at: now_unix_secs() - 10,
                },
            }))
            .await;

        let mut tasks = Vec::new();
        for _ in 0..20 {
            let c = client.clone();
            tasks.push(tokio::spawn(async move {
                c.get_valid_access_token().await.unwrap().unwrap().0
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), "fresh_tok_1");
        }
        assert_eq!(hits.load(Ordering::Acquire), 1);
        assert_eq!(hook_calls.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn oauth_logout_during_refresh_does_not_resurrect_session() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let started_tx = Arc::new(tokio::sync::Mutex::new(Some(started_tx)));

        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                if let Some(tx) = started_tx.lock().await.take() {
                    let _ = tx.send(());
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
                let body = r#"{"access_token":"zombie_token","expires_in":3600}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let client = InnerTubeClient::new(None)
            .unwrap()
            .with_oauth_token_url(format!("http://{addr}/token"));
        client
            .set_oauth_state(Some(OAuthState {
                client_id: "cid".into(),
                client_secret: String::new(),
                tokens: OAuthTokens {
                    access_token: "stale".into(),
                    refresh_token: Some("rt".into()),
                    expires_at: now_unix_secs() - 10,
                },
            }))
            .await;

        let c_clone = client.clone();
        let refresh_task = tokio::spawn(async move { c_clone.get_valid_access_token().await });
        started_rx.await.unwrap();
        client.clear_auth().await;

        let res = refresh_task.await.unwrap().unwrap();
        assert!(res.is_none());
        assert!(!client.has_auth().await);
    }

    #[tokio::test]
    async fn innertube_caps_unfinished_chunked_json_before_eof() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (release, hold) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            socket.read_exact(&mut request[..1]).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .unwrap();
            let block = vec![b' '; 65536];
            for _ in 0..MAX_INNERTUBE_JSON_BYTES / block.len() {
                socket.write_all(b"10000\r\n").await.unwrap();
                socket.write_all(&block).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
            }
            socket.write_all(b"1\r\nx\r\n").await.unwrap();
            // Deliberately omit the final zero-length chunk until the client rejects the data.
            let _ = hold.await;
        });
        let client = InnerTubeClient::new(None).unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            client.post_innertube_with_auth(
                &base,
                "browse",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            ),
        )
        .await
        .expect("client waited for EOF")
        .unwrap_err();
        release.send(()).unwrap();
        server.await.unwrap();
        assert!(matches!(
            result.downcast_ref::<ApiError>(),
            Some(ApiError::ResponseTooLarge { .. })
        ));
    }

    #[tokio::test]
    async fn innertube_error_classification_handles_html_503_invalid_json_401_and_429() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        async fn serve_once(raw_http: &'static str) -> String {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let _ = sock.write_all(raw_http.as_bytes()).await;
                }
            });
            format!("http://{addr}")
        }

        let client = InnerTubeClient::new(None).unwrap();

        let base_503 = serve_once(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/html\r\nContent-Length: 19\r\nConnection: close\r\n\r\n<html>503</html>\r\n",
        )
        .await;
        let err_503 = client
            .post_innertube_with_auth(
                &base_503,
                "rate",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_503.downcast_ref::<ApiError>(),
            Some(ApiError::ServerError { status: 503, .. })
        ));

        let base_401 = serve_once(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        let err_401 = client
            .post_innertube_with_auth(
                &base_401,
                "rate",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_401.downcast_ref::<ApiError>(),
            Some(ApiError::Unauthorized { status: 401, .. })
        ));

        let base_429 = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await;
        let err_429 = client
            .post_innertube_with_auth(
                &base_429,
                "rate",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_429.downcast_ref::<ApiError>(),
            Some(ApiError::RateLimited {
                retry_after_secs: Some(7),
                ..
            })
        ));

        let paused = client
            .clone()
            .post_innertube_with_auth(
                &base_429,
                "rate",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            paused.downcast_ref::<ApiError>(),
            Some(ApiError::CircuitOpen { .. })
        ));

        let base_bad_json = serve_once(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{not_json!!",
        )
        .await;
        let err_json = client
            .post_innertube_with_auth(
                &base_bad_json,
                "rate",
                InnerTubeClientKind::WebRemix,
                json!({}),
                false,
            )
            .await
            .unwrap_err();
        assert!(matches!(
            err_json.downcast_ref::<ApiError>(),
            Some(ApiError::InvalidJson { .. })
        ));
    }

    #[tokio::test]
    async fn oauth_refresh_hook_receives_epoch_and_skips_after_account_switch() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (req_seen_tx, req_seen_rx) = tokio::sync::oneshot::channel::<()>();
        let (allow_resp_tx, allow_resp_rx) = tokio::sync::oneshot::channel::<()>();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let _ = req_seen_tx.send(());
            let _ = allow_resp_rx.await;
            let body =
                r#"{"access_token":"old_account_fresh","expires_in":3600,"token_type":"Bearer"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let client = InnerTubeClient::new(None)
            .unwrap()
            .with_oauth_token_url(format!("http://{addr}/token"));
        let hook_calls = Arc::new(AtomicU64::new(0));
        let hook_calls_c = hook_calls.clone();
        client
            .set_token_refresh_hook(Arc::new(move |_epoch, _tokens| {
                hook_calls_c.fetch_add(1, Ordering::AcqRel);
            }))
            .await;

        client
            .set_oauth_state(Some(OAuthState {
                client_id: "acct_a".into(),
                client_secret: String::new(),
                tokens: OAuthTokens {
                    access_token: "stale_a".into(),
                    refresh_token: Some("rt_a".into()),
                    expires_at: now_unix_secs() - 10,
                },
            }))
            .await;
        let epoch_a = client.auth_epoch();

        let client_bg = client.clone();
        let refresh_task = tokio::spawn(async move { client_bg.get_valid_access_token().await });
        req_seen_rx.await.unwrap();

        // Account switches from A to B while A's refresh is in flight.
        client
            .set_oauth_state(Some(OAuthState {
                client_id: "acct_b".into(),
                client_secret: String::new(),
                tokens: OAuthTokens {
                    access_token: "active_b".into(),
                    refresh_token: Some("rt_b".into()),
                    expires_at: now_unix_secs() + 3600,
                },
            }))
            .await;
        assert!(client.auth_epoch() > epoch_a);

        let _ = allow_resp_tx.send(());
        let res = refresh_task.await.unwrap().unwrap();
        assert!(res.is_none());
        assert_eq!(hook_calls.load(Ordering::Acquire), 0);
        let (tok, _) = client.get_valid_access_token().await.unwrap().unwrap();
        assert_eq!(tok, "active_b");
    }

    #[test]
    fn canary_secrets_are_redacted_from_error_strings() {
        let canary_access = "ya29.CANARY_ACCESS_TOKEN_XYZ987";
        let canary_refresh = "1//CANARY_REFRESH_TOKEN_ABC654";
        let canary_url =
            "https://rr1---sn.googlevideo.com/videoplayback?expire=999&sig=CANARY_SIG_123";
        let raw = format!(
            "Failed request to {canary_url} with token {canary_access} and refresh {canary_refresh}"
        );
        let redacted = redact_sensitive(&raw);
        assert!(!redacted.contains("CANARY_ACCESS_TOKEN_XYZ987"));
        assert!(!redacted.contains("CANARY_REFRESH_TOKEN_ABC654"));
        assert!(!redacted.contains("CANARY_SIG_123"));
        assert!(redacted.contains("https://rr1---sn.googlevideo.com/videoplayback?<redacted>"));
    }
}
