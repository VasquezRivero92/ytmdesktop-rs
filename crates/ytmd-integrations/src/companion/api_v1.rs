use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot, RwLock, Semaphore};
use tower_http::cors::{Any, CorsLayer};
use ytmd_core::{
    AppConfig, CompanionAuthToken, ConfigPersistence, PendingAuthRequest, PlayerCommand,
    PlayerCommandSendError, PlayerCommandSender, PlayerEvent, PlayerState, PlayerStateStore,
    RepeatMode,
};

pub const MAX_TEMP_CODES: usize = 64;
pub const MAX_APP_ID_LEN: usize = 128;
pub const MAX_APP_NAME_LEN: usize = 128;
pub const MAX_PENDING_AUTH_PROMPTS: usize = 8;
pub const MAX_HTTP_BODY_BYTES: usize = 64 * 1024;
pub const MAX_WS_CONNECTIONS: usize = 16;
pub const MAX_COMMAND_LEN: usize = 64;
pub const MAX_ID_LEN: usize = 128;
const REQUEST_CODE_COOLDOWN: Duration = Duration::from_secs(2);
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(5);
const WS_AUTH_CHECK_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct CompanionSharedState {
    pub store: PlayerStateStore,
    pub cmd_tx: PlayerCommandSender,
    pub auth_prompt_tx: mpsc::Sender<PendingAuthRequest>,
    pub config: Arc<RwLock<AppConfig>>,
    pub persistence: Option<Arc<dyn ConfigPersistence>>,
    pub temp_codes: Arc<RwLock<HashMap<String, TempAuthEntry>>>,
    pub auth_prompt_permits: Arc<Semaphore>,
    pub ws_permits: Arc<Semaphore>,
}

#[derive(Clone)]
pub struct TempAuthEntry {
    pub app_id: String,
    pub app_name: String,
    pub code: String,
    pub created_at: Instant,
    pub expires_at: Instant,
}

pub fn transform_player_state(state: &PlayerState) -> Value {
    json!({
        "player": {
            "trackState": state.track_state,
            "videoProgress": state.video_progress,
            "volume": state.volume,
            "muted": state.muted,
            "adPlaying": state.ad_playing,
            "queue": state.queue.as_ref().map(|q| json!({
                "autoplay": q.autoplay,
                "items": q.items,
                "automixItems": q.automix_items,
                "isGenerating": q.is_generating,
                "isInfinite": q.is_infinite,
                "repeatMode": q.repeat_mode,
                "selectedItemIndex": q.selected_item_index,
                "shuffleEnabled": q.shuffle_enabled
            }))
        },
        "video": state.video_details.as_ref().map(|v| json!({
            "author": v.author,
            "channelId": v.channel_id,
            "title": v.title,
            "album": v.album,
            "albumId": v.album_id,
            "likeStatus": v.like_status,
            "thumbnails": v.thumbnails,
            "durationSeconds": v.duration_seconds,
            "id": v.id,
            "isLive": v.is_live,
            "videoType": v.video_type,
            "metadataFilled": state.has_full_metadata
        })),
        "playlistId": state.playlist_id
    })
}

pub fn build_router(shared: CompanionSharedState, cors_wildcard: bool) -> Router {
    let cors = if cors_wildcard {
        CorsLayer::new()
            .allow_origin(Any)
            .allow_methods(Any)
            .allow_headers(Any)
    } else {
        CorsLayer::new()
    };

    Router::new()
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("remote.html")) }),
        )
        .route("/metadata", get(get_metadata))
        .route("/api/v1/state", get(get_state))
        .route("/api/v1/command", post(post_command))
        .route("/api/v1/auth/requestcode", post(post_request_code))
        .route("/api/v1/auth/request", post(post_request_token))
        .route("/api/v1/realtime", get(ws_realtime))
        .layer(axum::extract::DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(cors)
        .with_state(shared)
}

async fn get_metadata() -> Json<Value> {
    Json(json!({ "apiVersions": ["v1"] }))
}

async fn check_auth(headers: &HeaderMap, config: &Arc<RwLock<AppConfig>>) -> bool {
    let Some(token) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(|s| {
            s.trim()
                .strip_prefix("Bearer ")
                .unwrap_or(s.trim())
                .to_string()
        })
    else {
        return false;
    };
    let cfg = config.read().await;
    cfg.integrations
        .companion_auth_tokens
        .iter()
        .any(|t| !t.token.is_empty() && t.token == token)
}

async fn get_state(State(shared): State<CompanionSharedState>, headers: HeaderMap) -> Response {
    if !check_auth(&headers, &shared.config).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "UNAUTHORIZED" })),
        )
            .into_response();
    }
    let state = shared.store.get_state().await;
    Json(transform_player_state(&state)).into_response()
}

#[derive(Deserialize)]
struct CommandBody {
    command: String,
    data: Option<Value>,
}

async fn post_command(
    State(shared): State<CompanionSharedState>,
    headers: HeaderMap,
    Json(body): Json<CommandBody>,
) -> Response {
    if !check_auth(&headers, &shared.config).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "UNAUTHORIZED" })),
        )
            .into_response();
    }
    if body.command.len() > MAX_COMMAND_LEN {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "INVALID_COMMAND" })),
        )
            .into_response();
    }

    let cmd = match body.command.as_str() {
        "playPause" => Some(PlayerCommand::PlayPause),
        "play" => Some(PlayerCommand::Play),
        "pause" => Some(PlayerCommand::Pause),
        "volumeUp" => Some(PlayerCommand::VolumeUp),
        "volumeDown" => Some(PlayerCommand::VolumeDown),
        "setVolume" => {
            let vol = body.data.as_ref().and_then(|v| v.as_u64());
            match vol {
                Some(v) if v <= 100 => Some(PlayerCommand::SetVolume(v as u8)),
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_VOLUME" })),
                    )
                        .into_response()
                }
            }
        }
        "mute" => Some(PlayerCommand::Mute),
        "unmute" => Some(PlayerCommand::Unmute),
        "seekTo" => {
            let pos = body.data.as_ref().and_then(|v| v.as_f64());
            match pos {
                Some(p) if p >= 0.0 => Some(PlayerCommand::SeekTo(p)),
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_POSITION" })),
                    )
                        .into_response()
                }
            }
        }
        "changeVideo" => {
            let video_id = body
                .data
                .as_ref()
                .and_then(|d| d.get("videoId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let playlist_id = body
                .data
                .as_ref()
                .and_then(|d| d.get("playlistId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if video_id.as_ref().is_some_and(|s| s.len() > MAX_ID_LEN)
                || playlist_id.as_ref().is_some_and(|s| s.len() > MAX_ID_LEN)
            {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "INVALID_ID_LENGTH" })),
                )
                    .into_response();
            }
            match video_id {
                Some(vid) => Some(PlayerCommand::PlayVideo {
                    video_id: vid,
                    playlist_id,
                }),
                None => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_CHANGE_VIDEO_REQUEST" })),
                    )
                        .into_response()
                }
            }
        }
        "next" => Some(PlayerCommand::Next),
        "previous" => Some(PlayerCommand::Previous),
        "repeatMode" => {
            let mode = body
                .data
                .as_ref()
                .and_then(|v| v.as_i64())
                .and_then(|n| RepeatMode::try_from(n as i32).ok());
            match mode {
                Some(m) => Some(PlayerCommand::SetRepeatMode(m)),
                None => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_REPEAT_MODE" })),
                    )
                        .into_response()
                }
            }
        }
        "shuffle" => Some(PlayerCommand::ToggleShuffle),
        "playQueueIndex" => {
            let idx = body.data.as_ref().and_then(|v| v.as_u64());
            match idx {
                Some(i) => Some(PlayerCommand::PlayQueueIndex(i as usize)),
                None => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_QUEUE_INDEX" })),
                    )
                        .into_response()
                }
            }
        }
        "toggleLike" => Some(PlayerCommand::ToggleLike),
        "toggleDislike" => Some(PlayerCommand::ToggleDislike),
        "queueAdd" => {
            let video_id = body
                .data
                .as_ref()
                .and_then(|d| d.get("videoId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let playlist_id = body
                .data
                .as_ref()
                .and_then(|d| d.get("playlistId"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if video_id.as_ref().is_some_and(|s| s.len() > MAX_ID_LEN)
                || playlist_id.as_ref().is_some_and(|s| s.len() > MAX_ID_LEN)
            {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "INVALID_ID_LENGTH" })),
                )
                    .into_response();
            }
            let index = body
                .data
                .as_ref()
                .and_then(|d| d.get("index"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            Some(PlayerCommand::QueueAdd {
                video_id,
                playlist_id,
                index,
            })
        }
        "queueRemove" => {
            let idx = body.data.as_ref().and_then(|v| v.as_u64());
            match idx {
                Some(i) => Some(PlayerCommand::QueueRemove(i as usize)),
                None => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_QUEUE_INDEX" })),
                    )
                        .into_response()
                }
            }
        }
        "queueMove" => {
            let from = body
                .data
                .as_ref()
                .and_then(|d| d.get("fromIndex"))
                .and_then(|v| v.as_u64());
            let to = body
                .data
                .as_ref()
                .and_then(|d| d.get("toIndex"))
                .and_then(|v| v.as_u64());
            match (from, to) {
                (Some(f), Some(t)) => Some(PlayerCommand::QueueMove {
                    from_index: f as usize,
                    to_index: t as usize,
                }),
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        Json(json!({ "error": "INVALID_QUEUE_INDEX" })),
                    )
                        .into_response()
                }
            }
        }
        _ => None,
    };

    if let Some(c) = cmd {
        match shared.cmd_tx.send(c) {
            Ok(()) => StatusCode::NO_CONTENT.into_response(),
            Err(PlayerCommandSendError::Full) => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "PLAYER_BUSY" })),
            )
                .into_response(),
            Err(PlayerCommandSendError::Closed) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "PLAYER_UNAVAILABLE" })),
            )
                .into_response(),
        }
    } else {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "UNKNOWN_COMMAND" })),
        )
            .into_response()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestCodeBody {
    app_id: String,
    app_name: String,
    #[allow(dead_code)]
    app_version: String,
}

#[derive(Serialize)]
struct RequestCodeResponse {
    code: String,
}

async fn post_request_code(
    State(shared): State<CompanionSharedState>,
    Json(body): Json<RequestCodeBody>,
) -> Response {
    let enabled = shared
        .config
        .read()
        .await
        .integrations
        .companion_server_auth_window_enabled;
    if !enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "AUTHORIZATION_DISABLED" })),
        )
            .into_response();
    }

    let app_id = body.app_id.trim();
    let app_name = body.app_name.trim();
    if app_id.is_empty()
        || app_id.len() > MAX_APP_ID_LEN
        || app_name.is_empty()
        || app_name.len() > MAX_APP_NAME_LEN
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "INVALID_APP_METADATA" })),
        )
            .into_response();
    }

    let now = Instant::now();
    let code = format!("{:04}", rand::thread_rng().gen_range(0..10000));
    let entry = TempAuthEntry {
        app_id: app_id.to_string(),
        app_name: app_name.to_string(),
        code: code.clone(),
        created_at: now,
        expires_at: now + Duration::from_secs(30),
    };
    {
        let mut codes = shared.temp_codes.write().await;
        codes.retain(|_, v| v.expires_at > now);
        if codes.get(app_id).is_some_and(|prev| {
            now.saturating_duration_since(prev.created_at) < REQUEST_CODE_COOLDOWN
        }) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "RATE_LIMITED" })),
            )
                .into_response();
        }
        if codes.len() >= MAX_TEMP_CODES && !codes.contains_key(app_id) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "TOO_MANY_PENDING_CODES" })),
            )
                .into_response();
        }
        codes.insert(app_id.to_string(), entry);
    }

    Json(RequestCodeResponse { code }).into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestTokenBody {
    app_id: String,
    code: String,
}

async fn post_request_token(
    State(shared): State<CompanionSharedState>,
    Json(body): Json<RequestTokenBody>,
) -> Response {
    let enabled = shared
        .config
        .read()
        .await
        .integrations
        .companion_server_auth_window_enabled;
    if !enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({ "error": "AUTHORIZATION_DISABLED" })),
        )
            .into_response();
    }

    let now = Instant::now();
    let entry = {
        let mut codes = shared.temp_codes.write().await;
        codes.retain(|_, v| v.expires_at > now);
        codes.remove(body.app_id.trim())
    };
    let Some(entry) = entry else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "AUTHORIZATION_INVALID" })),
        )
            .into_response();
    };
    if entry.code != body.code || now > entry.expires_at {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "AUTHORIZATION_INVALID" })),
        )
            .into_response();
    }

    let Ok(_permit) = shared.auth_prompt_permits.try_acquire() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "TOO_MANY_AUTH_PROMPTS" })),
        )
            .into_response();
    };

    let (resp_tx, resp_rx) = oneshot::channel();
    let req = PendingAuthRequest {
        request_id: uuid::Uuid::new_v4().to_string(),
        app_id: entry.app_id.clone(),
        app_name: entry.app_name.clone(),
        code: body.code,
        respond_to: resp_tx,
    };

    if let Err(err) = shared.auth_prompt_tx.try_send(req) {
        return match err {
            mpsc::error::TrySendError::Full(_) => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({ "error": "TOO_MANY_AUTH_PROMPTS" })),
            )
                .into_response(),
            mpsc::error::TrySendError::Closed(_) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "error": "AUTHORIZATION_UNAVAILABLE" })),
            )
                .into_response(),
        };
    }

    let approved = tokio::time::timeout(Duration::from_secs(30), resp_rx)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or(false);

    if !approved {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "AUTHORIZATION_DENIED" })),
        )
            .into_response();
    }

    let token = uuid::Uuid::new_v4().to_string().replace('-', "");
    let token_id = uuid::Uuid::new_v4().to_string();
    let save: ytmd_core::PersistFuture = {
        let mut cfg = shared.config.write().await;
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: token_id.clone(),
                app_id: entry.app_id,
                app_name: entry.app_name,
                token: token.clone(),
            });
        let snapshot = cfg.clone();
        if let Some(ref persistence) = shared.persistence {
            persistence.save_now_with_vault(snapshot)
        } else {
            Box::pin(async move {
                tokio::task::spawn_blocking(move || crate::vault::save_config_with_vault(&snapshot))
                    .await
                    .map_err(|e| format!("Persistence task failed: {e}"))
                    .and_then(|r| r.map_err(|e| e.to_string()))
            })
        }
    };

    let persist_res = save.await;
    if let Err(e) = persist_res {
        let mut cfg = shared.config.write().await;
        cfg.integrations
            .companion_auth_tokens
            .retain(|t| t.id != token_id);
        tracing::error!(%e, "Cannot save authorization");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }

    Json(json!({ "token": token })).into_response()
}

async fn ws_realtime(
    State(shared): State<CompanionSharedState>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, axum::extract::ws::rejection::WebSocketUpgradeRejection>,
) -> Response {
    if !check_auth(&headers, &shared.config).await {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(permit) = shared.ws_permits.clone().try_acquire_owned() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({ "error": "TOO_MANY_CONNECTIONS" })),
        )
            .into_response();
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rej) => return rej.into_response(),
    };
    ws.on_upgrade(move |socket| handle_ws(socket, shared, headers, permit))
}

async fn handle_ws(
    mut socket: WebSocket,
    shared: CompanionSharedState,
    headers: HeaderMap,
    _ws_permit: tokio::sync::OwnedSemaphorePermit,
) {
    let initial = shared.store.get_state().await;
    let init_payload = json!({
        "event": "state-update",
        "data": transform_player_state(&initial)
    });
    if tokio::time::timeout(
        WS_SEND_TIMEOUT,
        socket.send(Message::Text(init_payload.to_string().into())),
    )
    .await
    .is_err()
    {
        return;
    }

    let mut rx = shared.store.subscribe();
    let mut auth_interval = tokio::time::interval(WS_AUTH_CHECK_INTERVAL);
    auth_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Consume the immediate first tick
    auth_interval.tick().await;

    loop {
        tokio::select! {
            recv_res = rx.recv() => {
                match recv_res {
                    Ok(PlayerEvent::StateChanged(state)) => {
                        if !check_auth(&headers, &shared.config).await {
                            let _ = socket.send(Message::Close(None)).await;
                            break;
                        }
                        let payload = json!({
                            "event": "state-update",
                            "data": transform_player_state(&state)
                        });
                        if !matches!(
                            tokio::time::timeout(
                                WS_SEND_TIMEOUT,
                                socket.send(Message::Text(payload.to_string().into())),
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if !check_auth(&headers, &shared.config).await {
                            let _ = socket.send(Message::Close(None)).await;
                            break;
                        }
                        let latest = shared.store.get_state().await;
                        let payload = json!({
                            "event": "state-update",
                            "data": transform_player_state(&latest)
                        });
                        if !matches!(
                            tokio::time::timeout(
                                WS_SEND_TIMEOUT,
                                socket.send(Message::Text(payload.to_string().into())),
                            )
                            .await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            ws_msg = socket.recv() => {
                match ws_msg {
                    Some(Ok(Message::Ping(data))) => {
                        if !matches!(
                            tokio::time::timeout(WS_SEND_TIMEOUT, socket.send(Message::Pong(data))).await,
                            Ok(Ok(()))
                        ) {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {}
                }
            }
            _ = auth_interval.tick() => {
                if !check_auth(&headers, &shared.config).await {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    #[tokio::test]
    async fn metadata_and_auth_check() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(32, 16);
        let (auth_tx, _auth_rx) = mpsc::channel(8);
        let mut cfg = AppConfig::default();
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: "1".into(),
                app_id: "app".into(),
                app_name: "Test".into(),
                token: "secret-tok".into(),
            });

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);
        let home = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(home.status(), StatusCode::OK);
        assert!(home.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html"));

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/metadata")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/state")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let authed = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/state")
                    .header("Authorization", "secret-tok")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authed.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn request_code_prunes_expired_and_enforces_capacity_limit() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(32, 16);
        let (auth_tx, _auth_rx) = mpsc::channel(8);
        let mut cfg = AppConfig::default();
        cfg.integrations.companion_server_auth_window_enabled = true;

        let temp_codes = Arc::new(RwLock::new(HashMap::new()));
        // Seed one already-expired entry that should be pruned on next request.
        temp_codes.write().await.insert(
            "expired-app".to_string(),
            TempAuthEntry {
                app_id: "expired-app".to_string(),
                app_name: "Expired".to_string(),
                code: "0000".to_string(),
                created_at: Instant::now() - Duration::from_secs(60),
                expires_at: Instant::now() - Duration::from_secs(1),
            },
        );

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: temp_codes.clone(),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);

        for i in 0..MAX_TEMP_CODES {
            let body = json!({
                "appId": format!("app-{i}"),
                "appName": format!("Remote {i}"),
                "appVersion": "1.0.0"
            })
            .to_string();
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/v1/auth/requestcode")
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
        }

        // Expired entry was pruned; capacity is now exactly MAX_TEMP_CODES.
        assert!(!temp_codes.read().await.contains_key("expired-app"));
        assert_eq!(temp_codes.read().await.len(), MAX_TEMP_CODES);

        let overflow_body = json!({
            "appId": "overflow-app",
            "appName": "Overflow",
            "appVersion": "1.0.0"
        })
        .to_string();
        let overflow_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/requestcode")
                    .header("content-type", "application/json")
                    .body(Body::from(overflow_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(overflow_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn post_command_returns_503_when_controller_channel_closed() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, cmd_rx) = ytmd_core::player_command_channel(32, 16);
        drop(cmd_rx);
        let (auth_tx, _auth_rx) = mpsc::channel(8);
        let mut cfg = AppConfig::default();
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: "1".into(),
                app_id: "app".into(),
                app_name: "Test".into(),
                token: "secret-tok".into(),
            });

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"command":"play"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    }

    #[tokio::test]
    async fn post_command_returns_429_when_normal_queue_is_full() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(1, 4);
        cmd_tx.send(PlayerCommand::VolumeUp).unwrap();
        let (auth_tx, _auth_rx) = mpsc::channel(8);
        let mut cfg = AppConfig::default();
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: "1".into(),
                app_id: "app".into(),
                app_name: "Test".into(),
                token: "secret-tok".into(),
            });

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);

        // Normal command when normal queue is saturated must return 429 (not false 204).
        let busy = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"command":"next"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(busy.status(), StatusCode::TOO_MANY_REQUESTS);

        // Critical command (pause) still succeeds with 204 via critical channel.
        let crit = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"command":"pause"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(crit.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn post_command_rejects_oversized_body_and_command_strings() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(8, 4);
        let (auth_tx, _auth_rx) = mpsc::channel(4);
        let mut cfg = AppConfig::default();
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: "1".into(),
                app_id: "app".into(),
                app_name: "Test".into(),
                token: "secret-tok".into(),
            });

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);

        let big_payload = format!(
            r#"{{"command":"play","data":"{}"}}"#,
            "a".repeat(MAX_HTTP_BODY_BYTES + 1024)
        );
        let big_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(big_payload))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let long_cmd = format!(r#"{{"command":"{}"}}"#, "x".repeat(MAX_COMMAND_LEN + 1));
        let cmd_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(long_cmd))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cmd_resp.status(), StatusCode::BAD_REQUEST);

        let long_vid = format!(
            r#"{{"command":"changeVideo","data":{{"videoId":"{}"}}}}"#,
            "v".repeat(MAX_ID_LEN + 1)
        );
        let vid_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/command")
                    .header("Authorization", "secret-tok")
                    .header("content-type", "application/json")
                    .body(Body::from(long_vid))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(vid_resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn request_code_rate_limits_rapid_repeat_for_same_app() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(8, 4);
        let (auth_tx, _auth_rx) = mpsc::channel(4);
        let mut cfg = AppConfig::default();
        cfg.integrations.companion_server_auth_window_enabled = true;

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);
        let body = json!({
            "appId": "rapid-app",
            "appName": "Rapid",
            "appVersion": "1.0.0"
        })
        .to_string();

        let first = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/requestcode")
                    .header("content-type", "application/json")
                    .body(Body::from(body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);

        let second = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/requestcode")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn ws_realtime_enforces_max_connections_limit() {
        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(8, 4);
        let (auth_tx, _auth_rx) = mpsc::channel(4);
        let mut cfg = AppConfig::default();
        cfg.integrations
            .companion_auth_tokens
            .push(CompanionAuthToken {
                id: "1".into(),
                app_id: "app".into(),
                app_name: "Test".into(),
                token: "secret-tok".into(),
            });

        let ws_permits = Arc::new(Semaphore::new(1));
        let held = ws_permits.clone().try_acquire_owned().unwrap();

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: Arc::new(RwLock::new(cfg)),
            persistence: None,
            temp_codes: Arc::new(RwLock::new(HashMap::new())),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits,
        };
        let app = build_router(shared, true);
        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/realtime")
                    .header("Authorization", "secret-tok")
                    .header("Connection", "upgrade")
                    .header("Upgrade", "websocket")
                    .header("Sec-WebSocket-Version", "13")
                    .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
        drop(held);
    }

    #[tokio::test]
    async fn post_request_token_uses_single_writer_without_holding_lock_and_rolls_back_on_error() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use ytmd_core::{ConfigPersistence, PersistFuture};

        struct MockPersistence {
            config: Arc<RwLock<AppConfig>>,
            fail: AtomicBool,
            called: AtomicBool,
        }

        impl ConfigPersistence for MockPersistence {
            fn save_now_with_vault(&self, _snapshot: AppConfig) -> PersistFuture {
                let cfg = self.config.clone();
                let fail = self.fail.load(Ordering::Acquire);
                self.called.store(true, Ordering::Release);
                Box::pin(async move {
                    // Must NOT hold the config write lock across persistence I/O.
                    assert!(
                        cfg.try_write().is_ok(),
                        "config write lock was held during persistence I/O"
                    );
                    if fail {
                        Err("simulated disk failure".to_string())
                    } else {
                        Ok(())
                    }
                })
            }
        }

        let store = PlayerStateStore::new(80, false);
        let (cmd_tx, _cmd_rx) = ytmd_core::player_command_channel(8, 4);
        let (auth_tx, mut auth_rx) = mpsc::channel(4);
        let mut cfg = AppConfig::default();
        cfg.integrations.companion_server_auth_window_enabled = true;
        let config = Arc::new(RwLock::new(cfg));

        let temp_codes = Arc::new(RwLock::new(HashMap::new()));
        temp_codes.write().await.insert(
            "pair-app".to_string(),
            TempAuthEntry {
                app_id: "pair-app".to_string(),
                app_name: "Pair App".to_string(),
                code: "1234".to_string(),
                created_at: Instant::now(),
                expires_at: Instant::now() + Duration::from_secs(60),
            },
        );

        let mock = Arc::new(MockPersistence {
            config: config.clone(),
            fail: AtomicBool::new(true),
            called: AtomicBool::new(false),
        });

        let shared = CompanionSharedState {
            store,
            cmd_tx,
            auth_prompt_tx: auth_tx,
            config: config.clone(),
            persistence: Some(mock.clone()),
            temp_codes: temp_codes.clone(),
            auth_prompt_permits: Arc::new(Semaphore::new(MAX_PENDING_AUTH_PROMPTS)),
            ws_permits: Arc::new(Semaphore::new(MAX_WS_CONNECTIONS)),
        };
        let app = build_router(shared, true);

        tokio::spawn(async move {
            while let Some(req) = auth_rx.recv().await {
                let _ = req.respond_to.send(true);
            }
        });

        let fail_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/request")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"appId":"pair-app","code":"1234"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(mock.called.load(Ordering::Acquire));
        assert!(config
            .read()
            .await
            .integrations
            .companion_auth_tokens
            .is_empty());

        // Now succeed with a fresh code.
        mock.fail.store(false, Ordering::Release);
        temp_codes.write().await.insert(
            "pair-app".to_string(),
            TempAuthEntry {
                app_id: "pair-app".to_string(),
                app_name: "Pair App".to_string(),
                code: "5678".to_string(),
                created_at: Instant::now(),
                expires_at: Instant::now() + Duration::from_secs(60),
            },
        );
        let ok_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/auth/request")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"appId":"pair-app","code":"5678"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(
            config.read().await.integrations.companion_auth_tokens.len(),
            1
        );
    }
}
