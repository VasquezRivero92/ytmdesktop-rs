use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;
use tracing::{error, info, warn};
use ytmd_audio::AudioEngine;
use ytmd_core::{
    volume_to_amplitude, AbRepeat, AppConfig, LikeStatus, PlayerCommand, PlayerCommandReceiver,
    PlayerCommandSender, PlayerEvent, PlayerQueueItem, PlayerStateStore, SponsorSegment, Thumbnail,
    VideoDetails, VideoState, VideoType,
};
use ytmd_innertube::downloads::{export_playlist_m3u, DownloadManager};
use ytmd_innertube::{lyrics_client, sponsorblock, InnerTubeClient};
use ytmd_integrations::IntegrationManager;

type VideoStreamCache = Arc<RwLock<Option<(String, String, String)>>>;

#[allow(clippy::too_many_arguments)]
pub async fn run_controller(
    mut cmd_rx: PlayerCommandReceiver,
    cmd_tx: PlayerCommandSender,
    store: PlayerStateStore,
    innertube: InnerTubeClient,
    audio: AudioEngine,
    config: Arc<RwLock<AppConfig>>,
    config_saver: crate::config_saver::ConfigSaver,
    mut integrations: IntegrationManager,
) {
    integrations.sync_with_config().await;

    {
        let cfg_hook = config.clone();
        let store_hook = store.clone();
        let saver_hook = config_saver.clone();
        let innertube_hook = innertube.clone();
        innertube
            .set_token_refresh_hook(Arc::new(move |epoch, tokens| {
                let cfg_hook = cfg_hook.clone();
                let store_hook = store_hook.clone();
                let saver_hook = saver_hook.clone();
                let innertube_hook = innertube_hook.clone();
                tokio::spawn(async move {
                    if innertube_hook.auth_epoch() != epoch {
                        return;
                    }
                    let snapshot = {
                        let mut cfg = cfg_hook.write().await;
                        if innertube_hook.auth_epoch() != epoch || !cfg.auth.has_oauth() {
                            return;
                        }
                        cfg.auth.oauth_access_token = Some(tokens.access_token);
                        if let Some(rt) = tokens.refresh_token.filter(|s| !s.trim().is_empty()) {
                            cfg.auth.oauth_refresh_token = Some(rt);
                        }
                        cfg.auth.oauth_expires_at = Some(tokens.expires_at);
                        cfg.clone()
                    };
                    if innertube_hook.auth_epoch() != epoch {
                        return;
                    }
                    if let Err(e) = saver_hook
                        .save_now_with_vault_for_epoch(snapshot, epoch)
                        .await
                    {
                        store_hook.emit(PlayerEvent::Error(format!(
                            "Error al guardar tokens OAuth renovados: {e}"
                        )));
                    }
                });
            }))
            .await;
    }

    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    let mut last_finished_handled = false;
    let mut last_reported_pos: f64 = -1.0;
    let last_video_stream: VideoStreamCache = Arc::new(RwLock::new(None));
    let active_sponsor_segments: Arc<RwLock<Vec<SponsorSegment>>> =
        Arc::new(RwLock::new(Vec::new()));
    let mut ab_repeat = AbRepeat::default();
    let mut sleep_timer_end: Option<Instant> = None;
    let mut last_sleep_emitted_secs: Option<u64> = None;
    let mut last_keep_awake = false;
    let mut last_sponsor_skip_end: f64 = -1.0;
    let mut recovery_budget = StreamRecoveryBudget::default();
    let mut last_saved_pos_secs: f64 = 0.0;

    let mut mix_check = Instant::now();
    let mut adaptive_fade = None;
    let mut dirty_since: Option<Instant> = None;
    let mut pending: Option<
        std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + '_>>,
    > = None;
    let mut deferred_seek = None;
    let mut pause_on_load = false;
    let mut active_login_task: Option<tokio::task::JoinHandle<()>> = None;
    let start_track = |id: String, playlist_id, replace| {
        let (store, innertube, audio, config, config_saver, last, segments) = (
            &store,
            &innertube,
            &audio,
            &config,
            &config_saver,
            &last_video_stream,
            &active_sponsor_segments,
        );
        Box::pin(async move {
            play_video_internal(
                &id,
                playlist_id,
                replace,
                store,
                innertube,
                audio,
                config,
                config_saver,
                last,
                segments,
            )
            .await
        })
    };
    loop {
        tokio::select! {
            loaded=async {pending.as_mut().unwrap().await}, if pending.is_some()=>{
                pending = None;
                if loaded {
                    if let Some(pos) = deferred_seek.take() {
                        audio.seek(pos);
                    }
                    if pause_on_load {
                        audio.pause();
                        store.set_track_state(VideoState::Paused).await;
                    }
                }
            }
            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    PlayerCommand::SeekTo(pos) if pending.is_some() => deferred_seek = Some(pos),
                    PlayerCommand::PlayPause if pending.is_some() => {
                        pause_on_load = !pause_on_load;
                        if pause_on_load {
                            audio.pause();
                        }
                    }
                    PlayerCommand::Pause if pending.is_some() => {
                        pause_on_load = true;
                        audio.pause();
                    }
                    PlayerCommand::Play if pending.is_some() => pause_on_load = false,
                    PlayerCommand::Play => {
                        let audio_st = audio.status();
                        let st = store.get_state().await;
                        if (audio_st.is_finished || !audio_st.has_track)
                            && st.video_details.is_some()
                        {
                            if let Some(video) = st.video_details {
                                last_finished_handled = false;
                                last_reported_pos = -1.0;
                                ab_repeat = AbRepeat::default();
                                last_sponsor_skip_end = -1.0;
                                adaptive_fade = None;
                                pending = Some(start_track(video.id, st.playlist_id, false));
                                deferred_seek = None;
                                pause_on_load = false;
                                last_saved_pos_secs = 0.0;
                            }
                        } else {
                            audio.play();
                            store.set_track_state(VideoState::Playing).await;
                        }
                    }
                    PlayerCommand::Pause => {
                        audio.pause();
                        store.set_track_state(VideoState::Paused).await;
                        let pos = audio.status().position_secs;
                        if pos > 0.0 {
                            let snapshot = {
                                let mut cfg = config.write().await;
                                if cfg.private_listening {
                                    None
                                } else {
                                    cfg.state.last_position_secs = pos;
                                    last_saved_pos_secs = pos;
                                    Some(cfg.clone())
                                }
                            };
                            if let Some(snap) = snapshot {
                                config_saver.schedule_save(snap);
                            }
                        }
                    }
                    PlayerCommand::PlayPause => {
                        let st = store.get_state().await;
                        if st.track_state == VideoState::Playing {
                            audio.pause();
                            store.set_track_state(VideoState::Paused).await;
                        } else if let Some(video) = st.video_details {
                            let audio_st = audio.status();
                            if audio_st.is_finished || !audio_st.has_track {
                                last_finished_handled = false;
                                last_reported_pos = -1.0;
                                ab_repeat = AbRepeat::default();
                                last_sponsor_skip_end = -1.0;
                                adaptive_fade = None;
                                pending = Some(start_track(video.id, st.playlist_id, false));
                                deferred_seek = None;
                                pause_on_load = false;
                                last_saved_pos_secs = 0.0;
                            } else {
                                audio.play();
                                store.set_track_state(VideoState::Playing).await;
                            }
                        } else if let Some(q) = st.queue {
                            if let Some(first) = q.items.first() {
                                let _ = cmd_tx.send(PlayerCommand::PlayVideo {
                                    video_id: first.video_id.clone(),
                                    playlist_id: st.playlist_id,
                                });
                            }
                        }
                    }
                    PlayerCommand::Stop => {
                        pending = None;
                        recovery_budget.reset_for_new_track();
                        audio.stop();
                        last_reported_pos = -1.0;
                        store.set_track_state(VideoState::Unknown).await;
                    }
                    PlayerCommand::SeekTo(secs) => {
                        let audio_st = audio.status();
                        if audio_st.is_finished || !audio_st.has_track {
                            let st = store.get_state().await;
                            if let Some(video) = st.video_details {
                                last_finished_handled = false;
                                last_reported_pos = secs;
                                ab_repeat = AbRepeat::default();
                                last_sponsor_skip_end = -1.0;
                                adaptive_fade = None;
                                pending = Some(start_track(video.id, st.playlist_id, false));
                                deferred_seek = Some(secs);
                                pause_on_load = false;
                                last_saved_pos_secs = secs;
                                store.set_progress(secs).await;
                                continue;
                            }
                        }
                        audio.seek(secs);
                        last_reported_pos = secs;
                        store.set_progress(secs).await;
                    }
                    PlayerCommand::SetVolume(vol) => {
                        let ratio = config.read().await.playback.ratio_volume;
                        let clamped = vol.min(100);
                        audio.set_volume(volume_to_amplitude(clamped, ratio));
                        store.set_volume(clamped).await;
                        let mut cfg = config.write().await;
                        cfg.state.volume = clamped;
                        dirty_since = Some(Instant::now());
                    }
                    PlayerCommand::VolumeUp => {
                        let current = store.get_state().await.volume;
                        let _ = cmd_tx.send(PlayerCommand::SetVolume(current.saturating_add(5).min(100)));
                    }
                    PlayerCommand::VolumeDown => {
                        let current = store.get_state().await.volume;
                        let _ = cmd_tx.send(PlayerCommand::SetVolume(current.saturating_sub(5)));
                    }
                    PlayerCommand::Mute => {
                        audio.set_muted(true);
                        store.set_muted(true).await;
                        let mut cfg = config.write().await;
                        cfg.state.muted = true;
                        dirty_since = Some(Instant::now());
                    }
                    PlayerCommand::Unmute => {
                        audio.set_muted(false);
                        store.set_muted(false).await;
                        let mut cfg = config.write().await;
                        cfg.state.muted = false;
                        dirty_since = Some(Instant::now());
                    }
                    PlayerCommand::ToggleMute => {
                        let muted = store.get_state().await.muted;
                        let _ = cmd_tx.send(if muted {
                            PlayerCommand::Unmute
                        } else {
                            PlayerCommand::Mute
                        });
                    }
                    PlayerCommand::SetRepeatMode(mode) => {
                        audio.clear_gapless_next();
                        store.set_repeat_mode(mode).await;
                    }
                    PlayerCommand::CycleRepeat => {
                        audio.clear_gapless_next();
                        store.cycle_repeat_mode().await;
                    }
                    PlayerCommand::ToggleShuffle => {
                        audio.clear_gapless_next();
                        store.toggle_shuffle().await;
                    }
                    PlayerCommand::PlayVideo {
                        video_id,
                        playlist_id,
                    } => {
                        last_finished_handled = false;
                        last_reported_pos = -1.0;
                        recovery_budget.reset_for_new_track();
                        ab_repeat = AbRepeat::default();
                        last_sponsor_skip_end = -1.0;
                        adaptive_fade = None;
                        pending = Some(start_track(video_id, playlist_id, true));
                        deferred_seek = None;
                        pause_on_load = false;
                        last_saved_pos_secs = 0.0;
                    }
                    PlayerCommand::PlaySelection(items) => {
                        if !items.is_empty(){
                            store.update(|s|s.playlist_id=None).await;
                            store.set_queue_items(items,0).await;
                            let _=cmd_tx.send(PlayerCommand::PlayQueueIndex(0));
                        }
                    }
                    PlayerCommand::PlayTrackList {
                        items,
                        start_index,
                        playlist_id,
                    } => {
                        if !items.is_empty() {
                            let idx = start_index.min(items.len() - 1);
                            store.update(|s| s.playlist_id = playlist_id).await;
                            store.set_queue_items(items, idx).await;
                            let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(idx));
                        }
                    }
                    PlayerCommand::PlayQueueIndex(idx) => {
                        if let Some(item) = store.select_queue_index(idx).await {
                            let playlist_id = store.get_state().await.playlist_id;
                            last_finished_handled = false;
                            last_reported_pos = -1.0;
                            recovery_budget.reset_for_new_track();
                            ab_repeat = AbRepeat::default();
                            last_sponsor_skip_end = -1.0;
                            adaptive_fade = None;
                            pending = Some(start_track(item.video_id, playlist_id, false));
                            deferred_seek = None;
                            pause_on_load = false;
                            last_saved_pos_secs = 0.0;
                        }
                    }
                    PlayerCommand::Next => {
                        if let Some(next_idx) = store.next_index(true).await {
                            let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(next_idx));
                        }
                    }
                    PlayerCommand::Previous => {
                        let audio_st = audio.status();
                        let pos = audio_st.position_secs;
                        if pos > 5.0 {
                            if audio_st.is_finished || !audio_st.has_track {
                                let st = store.get_state().await;
                                if let Some(video) = st.video_details {
                                    last_finished_handled = false;
                                    last_reported_pos = -1.0;
                                    ab_repeat = AbRepeat::default();
                                    last_sponsor_skip_end = -1.0;
                                    adaptive_fade = None;
                                    pending = Some(start_track(video.id, st.playlist_id, false));
                                    deferred_seek = None;
                                    pause_on_load = false;
                                    last_saved_pos_secs = 0.0;
                                }
                            } else {
                                audio.seek(0.0);
                                store.set_progress(0.0).await;
                            }
                        } else if let Some(prev_idx) = store.prev_index().await {
                            let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(prev_idx));
                        }
                    }
                    PlayerCommand::QueueAdd {
                        video_id,
                        playlist_id,
                        index,
                    } => {
                        audio.clear_gapless_next();
                        let innertube = innertube.clone();
                        let store = store.clone();
                        tokio::spawn(async move {
                            if let Some(vid) = video_id {
                                if let Ok((mut items, _, _)) = innertube.get_watch_queue(Some(&vid), None).await
                                {
                                    if let Some(first) = items.drain(..).next() {
                                        store.add_to_queue(first, index).await;
                                    }
                                }
                            } else if let Some(pid) = playlist_id {
                                if let Ok(detail) = innertube.get_browse(&format!("VL{pid}")).await {
                                    for (offset, item) in detail.tracks.into_iter().enumerate() {
                                        store.add_to_queue(item, index + offset).await;
                                    }
                                }
                            }
                        });
                    }
                    PlayerCommand::QueueRemove(idx) => {
                        audio.clear_gapless_next();
                        store.remove_from_queue(idx).await;
                    }
                    PlayerCommand::QueueMove {
                        from_index,
                        to_index,
                    } => {
                        audio.clear_gapless_next();
                        store.move_in_queue(from_index, to_index).await;
                    }
                    PlayerCommand::ToggleLike => {
                        if let Some(token) = store.begin_toggle_like(LikeStatus::Like).await {
                            let signed_in = config.read().await.auth.is_signed_in();
                            if signed_in {
                                let it = innertube.clone();
                                let st_store = store.clone();
                                tokio::spawn(async move {
                                    if let Err(e) =
                                        it.rate_video(&token.video_id, token.optimistic).await
                                    {
                                        warn!(video_id = %token.video_id, error = %e, "Failed to rate video");
                                        if st_store.rollback_like_mutation(&token).await {
                                            st_store.emit(PlayerEvent::Error(format!(
                                                "No se pudo guardar la valoración: {e}"
                                            )));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    PlayerCommand::ToggleDislike => {
                        if let Some(token) = store.begin_toggle_like(LikeStatus::Dislike).await {
                            let signed_in = config.read().await.auth.is_signed_in();
                            if signed_in {
                                let it = innertube.clone();
                                let st_store = store.clone();
                                tokio::spawn(async move {
                                    if let Err(e) =
                                        it.rate_video(&token.video_id, token.optimistic).await
                                    {
                                        warn!(video_id = %token.video_id, error = %e, "Failed to rate video");
                                        if st_store.rollback_like_mutation(&token).await {
                                            st_store.emit(PlayerEvent::Error(format!(
                                                "No se pudo guardar la valoración: {e}"
                                            )));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    PlayerCommand::SetLikeStatus(status) => {
                        if let Some(token) = store.begin_like_mutation(status).await {
                            let signed_in = config.read().await.auth.is_signed_in();
                            if signed_in {
                                let it = innertube.clone();
                                let st_store = store.clone();
                                tokio::spawn(async move {
                                    if let Err(e) =
                                        it.rate_video(&token.video_id, token.optimistic).await
                                    {
                                        warn!(video_id = %token.video_id, error = %e, "Failed to rate video");
                                        if st_store.rollback_like_mutation(&token).await {
                                            st_store.emit(PlayerEvent::Error(format!(
                                                "No se pudo guardar la valoración: {e}"
                                            )));
                                        }
                                    }
                                });
                            }
                        }
                    }
                    PlayerCommand::Search {
                        query,
                        filter,
                        mut respond_to,
                    } => {
                        let it = innertube.clone();
                        let hide_explicit = config.read().await.playback.hide_explicit;
                        tokio::spawn(async move {
                            let res = tokio::select!{res=it.search(&query, filter)=>res,_=respond_to.closed()=>return}
                                            .map(|mut items| {
                                                if hide_explicit {
                                                    items.retain(|item| !item.is_explicit);
                                                }
                                                items
                                            })
                                            .map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadHome { respond_to } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_home().await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadExplore { respond_to } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_explore().await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadBrowse {
                        browse_id,
                        respond_to,
                    } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_browse(&browse_id).await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadLibraryPlaylists { respond_to } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_library_playlists().await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadLibraryFull { respond_to } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_library_full().await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::LoadAccountInfo { respond_to } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_account_info().await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::VerifyAndImportAccount { cookie, respond_to } => {
                        let res = verify_and_import_account(&cookie, &innertube, &config, &config_saver).await;
                        let _ = respond_to.send(res);
                    }
                    PlayerCommand::StartBrowserLogin { respond_to } => {
                        if let Some(prev) = active_login_task.take() {
                            prev.abort();
                        }
                        let it = innertube.clone();
                        let cfg = config.clone();
                        let saver = config_saver.clone();
                        active_login_task = Some(tokio::spawn(async move {
                            let profile_dir = AppConfig::config_dir().join("browser-auth");
                            let res = match ytmd_innertube::browser_login::run_browser_login(&profile_dir).await
                            {
                                Ok(cookie) => verify_and_import_account(&cookie, &it, &cfg, &saver).await,
                                Err(e) => Err(e.to_string()),
                            };
                            let _ = respond_to.send(res);
                        }));
                    }
                    PlayerCommand::StartOAuthWebLogin {
                        client_id,
                        client_secret,
                        respond_to,
                    } => {
                        if let Some(prev) = active_login_task.take() {
                            prev.abort();
                        }
                        let it = innertube.clone();
                        let cfg = config.clone();
                        let saver = config_saver.clone();
                        active_login_task = Some(tokio::spawn(async move {
                            let res = start_oauth_web_login(&client_id, &client_secret, &it, &cfg, &saver).await;
                            let _ = respond_to.send(res);
                        }));
                    }
                    PlayerCommand::Logout => {
                        if let Some(prev) = active_login_task.take() {
                            prev.abort();
                        }
                        innertube.clear_auth().await;
                        let epoch = innertube.auth_epoch();
                        let snapshot = {
                            let mut cfg = config.write().await;
                            cfg.auth.youtube_cookie = None;
                            cfg.auth.oauth_access_token = None;
                            cfg.auth.oauth_refresh_token = None;
                            cfg.auth.oauth_expires_at = None;
                            cfg.clone()
                        };
                        if let Err(e) = config_saver.save_now_with_vault_for_epoch(snapshot, epoch).await {
                            store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                        }
                    }
                    PlayerCommand::LoadLyrics {
                        browse_id,
                        respond_to,
                    } => {
                        let it = innertube.clone();
                        tokio::spawn(async move {
                            let res = it.get_lyrics(&browse_id).await.map_err(|e| e.to_string());
                            let _ = respond_to.send(res);
                        });
                    }
                    PlayerCommand::ResolveVideoStream {
                        video_id,
                        mut respond_to,
                    } => {
                        let it = innertube.clone();
                        let cache = last_video_stream.clone();
                        tokio::spawn(async move {
                            let result=tokio::select!{
                                result=it.resolve_video_stream(&video_id)=>result,
                                _=respond_to.closed()=>return
                            };
                            match result {
                                Ok(pair) => {
                                    let _ = respond_to.send(Ok(pair));
                                }
                                Err(e) => {
                                    if let Some((cached_id, url, ua)) = cache.read().await.clone() {
                                        if cached_id == video_id {
                                            let _ = respond_to.send(Ok((url, ua)));
                                            return;
                                        }
                                    }
                                    let _ = respond_to.send(Err(e.to_string()));
                                }
                            }
                        });
                    }
                    PlayerCommand::UpdateCookie(cookie) => {
                        innertube.set_cookie(cookie).await;
                    }
                    PlayerCommand::ApplyPreferences(mut cfg) => {
                        let (snapshot, privacy_changed) = {
                            let mut shared = config.write().await;
                            merge_preferences_preserving_live_auth(&mut cfg, &shared);
                            let privacy_changed = cfg.private_listening != shared.private_listening;
                            if cfg.playback.crossfade_secs > 0.05 || cfg.smart_mix {
                                audio.clear_gapless_next();
                            }
                            if !cfg.smart_mix || cfg.beats()!=shared.beats() || !shared.smart_mix {
                                adaptive_fade = None;
                                audio.set_crossfade_secs(cfg.playback.crossfade_secs);
                            }
                            *shared = *cfg;
                            (shared.clone(), privacy_changed)
                        };
                        if let Err(e) = config_saver.save_now_with_vault(snapshot).await {
                            store.emit(PlayerEvent::Error(format!(
                                "No se guardaron los ajustes: {e}"
                            )));
                        }
                        if privacy_changed {
                            integrations.sync_with_config().await;
                        }
                    }
                    PlayerCommand::ReloadConfig => {
                        let cfg_snap = config.read().await.clone();
                        audio.set_equalizer(cfg_snap.equalizer.enabled, cfg_snap.equalizer.bands_db);
                        audio.set_normalize_volume(cfg_snap.playback.normalize_volume);
                        audio.set_skip_silence(cfg_snap.playback.skip_silence);
                        audio.set_crossfade_secs(cfg_snap.playback.crossfade_secs);
                        audio.set_speed(cfg_snap.playback.speed);
                        let _ = ytmd_integrations::autostart::set_autostart(cfg_snap.general.autostart);

                        integrations.sync_with_config().await;
                    }
                    PlayerCommand::SetPlaybackSpeed(speed) => {
                        let clamped = speed.clamp(0.5, 2.0);
                        audio.set_speed(clamped);
                        let mut cfg = config.write().await;
                        cfg.playback.speed = clamped;
                        let snapshot = cfg.clone();
                        drop(cfg);
                        if let Err(e) = config_saver.save_now(snapshot).await {
                            store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                        }
                    }
                    PlayerCommand::SetEqualizer { enabled, bands_db } => {
                        audio.set_equalizer(enabled, bands_db);
                        let mut cfg = config.write().await;
                        cfg.equalizer.enabled = enabled;
                        cfg.equalizer.bands_db = bands_db;
                        dirty_since = Some(Instant::now());
                    }
                    PlayerCommand::SetNormalizeVolume(enabled) => {
                        audio.set_normalize_volume(enabled);
                        let mut cfg = config.write().await;
                        cfg.playback.normalize_volume = enabled;
                        dirty_since = Some(Instant::now());
                    }
                    PlayerCommand::SetOutputDevice(dev) => {
                        audio.set_output_device(dev.clone());
                        let snapshot = {
                            let mut cfg = config.write().await;
                            cfg.switch_device(dev);
                            audio.set_equalizer(cfg.equalizer.enabled, cfg.equalizer.bands_db);
                            cfg.clone()
                        };
                        if let Err(e) = config_saver.save_now(snapshot).await {
                            store.emit(PlayerEvent::Error(format!("Error al guardar: {e}")));
                        }
                    }
                    PlayerCommand::SetSleepTimer(minutes) => {
                        let cfg = config.read().await;
                        audio.set_volume(volume_to_amplitude(
                            cfg.state.volume,
                            cfg.playback.ratio_volume,
                        ));
                        sleep_timer_end = minutes
                            .filter(|&m| m > 0)
                            .map(|m| Instant::now() + Duration::from_secs(m * 60));
                        last_sleep_emitted_secs = None;
                        let rem =
                            sleep_timer_end.map(|end| end.saturating_duration_since(Instant::now()).as_secs());
                        store.emit(PlayerEvent::SleepTimerRemaining(rem));
                    }
                    PlayerCommand::SetAbRepeat { a_secs, b_secs } => {
                        audio.clear_gapless_next();
                        ab_repeat = AbRepeat { a_secs, b_secs };
                    }
                    PlayerCommand::LoadDownloads => {
                        let dir = config.read().await.downloads_dir_path();
                        let dm = DownloadManager::new(dir);
                        store.emit(PlayerEvent::DownloadsUpdated(dm.list()));
                    }
                    PlayerCommand::DownloadTrack {
                        video_id,
                        title,
                        author,
                        album,
                        duration_seconds,
                        thumbnail_url,
                    } => {
                        let it = innertube.clone();
                        let st_store = store.clone();
                        let dir = config.read().await.downloads_dir_path();
                        st_store.emit(PlayerEvent::Toast(format!("Descargando «{title}»...")));
                        tokio::spawn(async move {
                            let dm = DownloadManager::new(dir);
                            match it.resolve_audio_stream(&video_id).await {
                                Ok(stream) => {
                                    match dm
                                        .download_stream(
                                            it.http_client(),
                                            &video_id,
                                            &title,
                                            &author,
                                            album,
                                            duration_seconds,
                                            thumbnail_url,
                                            &stream.url,
                                            &stream.mime_type,
                                            &stream.user_agent,
                                        )
                                        .await
                                    {
                                        Ok(_) => {
                                            st_store.emit(PlayerEvent::DownloadsUpdated(dm.list()));
                                            st_store.emit(PlayerEvent::Toast(format!(
                                                "Descargado offline: «{title}»"
                                            )));
                                        }
                                        Err(e) => {
                                            st_store.emit(PlayerEvent::Error(format!(
                                                "Error al descargar «{title}»: {e}"
                                            )));
                                        }
                                    }
                                }
                                Err(e) => {
                                    st_store.emit(PlayerEvent::Error(format!(
                                        "No se pudo resolver stream para descargar: {e}"
                                    )));
                                }
                            }
                        });
                    }
                    PlayerCommand::DeleteDownload(video_id) => {
                        let dir = config.read().await.downloads_dir_path();
                        let dm = DownloadManager::new(dir);
                        if let Ok(updated) = dm.delete(&video_id) {
                            store.emit(PlayerEvent::DownloadsUpdated(updated));
                            store.emit(PlayerEvent::Toast("Descarga eliminada".to_string()));
                        }
                    }
                    PlayerCommand::ExportPlaylistM3u {
                        title,
                        tracks,
                        path,
                    } => match export_playlist_m3u(&title, &tracks, &path) {
                        Ok(()) => {
                            store.emit(PlayerEvent::Toast(format!(
                                "Playlist exportada en {}",
                                path.display()
                            )));
                        }
                        Err(e) => {
                            store.emit(PlayerEvent::Error(format!("Error al exportar M3U: {e}")));
                        }
                    },
                    PlayerCommand::SetLyricsOffset {
                        video_id,
                        offset_ms,
                    } => {
                        let snapshot = {
                            let mut cfg = config.write().await;
                            if offset_ms == 0 {
                                cfg.lyrics.per_song_offsets_ms.remove(&video_id);
                            } else {
                                cfg.lyrics.per_song_offsets_ms.insert(video_id, offset_ms);
                            }
                            cfg.clone()
                        };
                        config_saver.schedule_save(snapshot);
                    }
                }
            }
            _ = ticker.tick() => {
                if dirty_since.is_some_and(|t| t.elapsed() >= Duration::from_millis(400)) {
                    dirty_since = None;
                    let snapshot = config.read().await.clone();
                    config_saver.schedule_save(snapshot);
                }
                let audio_st = audio.status();
                let (playback, volume, smart_mix, beats) = {
                    let cfg = config.read().await;
                    (cfg.playback.clone(), cfg.state.volume, cfg.smart_mix,cfg.beats())
                };

                // Keep screen awake while playing
                let want_awake = playback.keep_screen_awake && audio_st.is_playing;
                if want_awake != last_keep_awake {
                    last_keep_awake = want_awake;
                    ytmd_integrations::awake::set_keep_awake(want_awake);
                }

                // Sleep timer countdown
                if let Some(end) = sleep_timer_end {
                    let now = Instant::now();
                    let amp = volume_to_amplitude(volume, playback.ratio_volume);
                    let left = end.saturating_duration_since(now).as_secs_f32();
                    if left <= 30.0 {
                        audio.set_volume(amp * left / 30.0);
                    }
                    if now >= end {
                        pause_on_load = true;
                        sleep_timer_end = None;
                        last_sleep_emitted_secs = None;
                        audio.pause();
                        audio.set_volume(amp);
                        store.set_track_state(VideoState::Paused).await;
                        store.emit(PlayerEvent::SleepTimerRemaining(None));
                        store.emit(PlayerEvent::Toast(
                            "Temporizador finalizado — reproducción pausada".to_string(),
                        ));
                    } else {
                        let rem = end.saturating_duration_since(now).as_secs();
                        if last_sleep_emitted_secs != Some(rem) {
                            last_sleep_emitted_secs = Some(rem);
                            store.emit(PlayerEvent::SleepTimerRemaining(Some(rem)));
                        }
                    }
                }

                if pending.is_some() {
                    continue;
                }

                // Promote gapless transitions before checking audio_st.is_finished to avoid double-Next.
                let mut promoted_gapless = false;
                let current_audio_gen = audio.status().generation;
                while let Some(ev) = audio.take_gapless_transition() {
                    if ev.generation != current_audio_gen {
                        continue;
                    }
                    if let Some((_next_idx, item, playlist_id)) =
                        store.try_promote_gapless_next(&ev.video_id).await
                    {
                        let details = VideoDetails {
                                    id: item.video_id.clone(),
                                    title: item.title.clone(),
                                    author: item.author.clone(),
                                    album: item.album.clone(),
                                    album_id: item.album_id.clone(),
                                    channel_id: item.channel_id.clone().unwrap_or_default(),
                                    duration_seconds: item.duration_seconds,
                                    thumbnails: item.thumbnails.clone(),
                                    video_type: VideoType::MusicAudio,
                                    like_status: LikeStatus::Unknown,
                                    is_live: false,
                                };
                                store.set_track(details.clone(), playlist_id).await;
                                store.set_progress(0.0).await;
                                store.set_track_state(VideoState::Playing).await;
                                *active_sponsor_segments.write().await = Vec::new();
                                last_finished_handled = false;
                                last_reported_pos = 0.0;
                                last_saved_pos_secs = 0.0;
                                ab_repeat = AbRepeat::default();
                                last_sponsor_skip_end = -1.0;
                                adaptive_fade = None;
                                recovery_budget.reset_for_new_track();
                                promoted_gapless = true;

                                let (downloads_dir, use_lrclib, use_sponsorblock, use_prefetch, crossfade_secs, smart_mix_cfg) = {
                                    let cfg = config.read().await;
                                    (
                                        cfg.downloads_dir_path(),
                                        cfg.lyrics.use_lrclib,
                                        cfg.playback.sponsorblock_enabled,
                                        cfg.playback.gapless_prefetch,
                                        cfg.playback.crossfade_secs,
                                        cfg.smart_mix,
                                    )
                                };
                                spawn_track_enrichment(
                                    innertube.clone(),
                                    store.clone(),
                                    active_sponsor_segments.clone(),
                                    details.id.clone(),
                                    details.title.clone(),
                                    details.author.clone(),
                                    details.album.clone(),
                                    details.duration_seconds,
                                    use_sponsorblock,
                                    use_lrclib,
                                );
                                if use_prefetch {
                                    spawn_next_prefetch_and_gapless(
                                        innertube.clone(),
                                        store.clone(),
                                        audio.clone(),
                                        details.id.clone(),
                                        downloads_dir,
                                        crossfade_secs <= 0.05 && !smart_mix_cfg,
                                    );
                                }
                    }
                }
                if promoted_gapless {
                    continue;
                }

                if let Some(err) = audio_st.last_error {
                    let is_expired_stream = audio_st.last_error_kind
                        == Some(ytmd_audio::AudioErrorKind::StreamExpired)
                        || err.contains("403")
                        || err.contains("Stream read error")
                        || err.contains("HTTP range request");
                    let is_buffering = store.track_state().await == VideoState::Buffering;
                    if is_expired_stream && (audio_st.has_track || is_buffering) {
                        if let Some(vid) = store.get_state().await.video_details.map(|v| v.id) {
                            if recovery_budget.try_consume(Instant::now()) {
                                let resume_pos = if audio_st.has_track && last_reported_pos > 1.0 {
                                    last_reported_pos
                                } else {
                                    0.0
                                };
                                warn!(video_id = %vid, resume_pos, error = %err, "Stream expired/blocked (403); refreshing visitorData and auto-recovering URL");
                                innertube.invalidate_visitor_data().await;
                                let playlist = store.get_state().await.playlist_id;
                                pending = Some(start_track(vid, playlist, false));
                                deferred_seek = Some(resume_pos);
                                pause_on_load = false;
                                continue;
                            }
                        }
                    }
                    if is_buffering {
                        store.set_track_state(VideoState::Paused).await;
                        store.emit(PlayerEvent::Error(err));
                    }
                }
                if audio_st.has_track {
                    if (audio_st.position_secs - last_reported_pos).abs() >= 0.2 {
                        last_reported_pos = audio_st.position_secs;
                        store.set_progress(audio_st.position_secs).await;
                    }
                    if audio_st.is_playing
                        && (audio_st.position_secs - last_saved_pos_secs).abs() >= 15.0
                    {
                        last_saved_pos_secs = audio_st.position_secs;
                        let snapshot = {
                            let mut cfg = config.write().await;
                            if cfg.private_listening {
                                None
                            } else {
                                cfg.state.last_position_secs = audio_st.position_secs;
                                Some(cfg.clone())
                            }
                        };
                        if let Some(snap) = snapshot {
                            config_saver.schedule_save(snap);
                        }
                    }

                    // A-B Repeat check
                    if audio_st.is_playing {
                        if let (Some(a), Some(b)) = (ab_repeat.a_secs, ab_repeat.b_secs) {
                            if b > a + 0.5 && audio_st.position_secs >= b {
                                audio.seek(a);
                                last_reported_pos = a;
                                store.set_progress(a).await;
                            }
                        }

                        // SponsorBlock auto-skip
                        if playback.sponsorblock_enabled {
                            let segs = active_sponsor_segments.read().await;
                            for seg in segs.iter() {
                                if audio_st.position_secs >= seg.start_secs
                                    && audio_st.position_secs < seg.end_secs - 0.4
                                    && (last_sponsor_skip_end - seg.end_secs).abs() > 0.5
                                {
                                    last_sponsor_skip_end = seg.end_secs;
                                    audio.seek(seg.end_secs);
                                    store.set_progress(seg.end_secs).await;
                                    store.emit(PlayerEvent::Toast(format!(
                                        "SponsorBlock: saltado ({})",
                                        seg.category
                                    )));
                                    break;
                                }
                            }
                        }
                    }

                    let current = store.track_state().await;
                    let target = if audio_st.is_playing {
                        VideoState::Playing
                    } else {
                        VideoState::Paused
                    };
                    if current != target && current != VideoState::Buffering {
                        store.set_track_state(target).await;
                    } else if current == VideoState::Buffering && audio_st.is_playing {
                        store.set_track_state(VideoState::Playing).await;
                    }

                    if smart_mix && audio_st.is_playing && mix_check.elapsed().as_secs() >= 3 {
                        mix_check = Instant::now();
                        adaptive_fade = audio.tempo().and_then(|bpm| AppConfig::mix_duration(beats,bpm));
                        audio.set_crossfade_secs(adaptive_fade.unwrap_or(playback.crossfade_secs));
                    }
                    let early = if smart_mix && audio_st.is_playing && ab_repeat.b_secs.is_none() {
                        if let Some(fade) = adaptive_fade {
                            store.near_end(audio_st.position_secs, fade as f64).await
                                && store.next_index(false).await.is_some()
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if (early || audio_st.is_finished) && !last_finished_handled {
                        last_finished_handled = true;
                        store.emit(PlayerEvent::TrackEnded);
                        if let Some(next_idx) = store.next_index(false).await {
                            let _ = cmd_tx.send(PlayerCommand::PlayQueueIndex(next_idx));
                        }
                    }
                }
            }
        }
    }
}

async fn verify_and_import_account(
    raw_input: &str,
    innertube: &InnerTubeClient,
    config: &Arc<RwLock<AppConfig>>,
    config_saver: &crate::config_saver::ConfigSaver,
) -> Result<(ytmd_core::AccountInfo, ytmd_core::LibraryData), String> {
    let normalized = ytmd_innertube::auth::normalize_cookie_input(raw_input).ok_or_else(|| {
        "No se encontró SAPISID en el texto pegado. Copia el comando cURL o el header Cookie desde music.youtube.com con la sesión iniciada.".to_string()
    })?;

    let start_epoch = innertube.auth_epoch();
    innertube.set_cookie(Some(normalized.clone())).await;
    let committed_epoch = innertube.auth_epoch();

    let account = match innertube.get_account_info().await {
        Ok(Some(acc)) => acc,
        Ok(None) => {
            if innertube.auth_epoch() == committed_epoch {
                let prev = config.read().await.auth.youtube_cookie.clone();
                innertube.set_cookie(prev).await;
            }
            return Err(
                "La cookie no corresponde a una sesión activa de YouTube Music.".to_string(),
            );
        }
        Err(e) => {
            if innertube.auth_epoch() == committed_epoch {
                let prev = config.read().await.auth.youtube_cookie.clone();
                innertube.set_cookie(prev).await;
            }
            return Err(format!("Error al verificar la cuenta: {e}"));
        }
    };

    if innertube.auth_epoch() != committed_epoch || committed_epoch == start_epoch {
        return Err("La sesión cambió durante la verificación de cuenta.".to_string());
    }

    let snapshot = {
        let mut cfg = config.write().await;
        cfg.auth.youtube_cookie = Some(normalized);
        cfg.clone()
    };
    if let Err(e) = config_saver
        .save_now_with_vault_for_epoch(snapshot, committed_epoch)
        .await
    {
        return Err(format!("Error al guardar: {e}"));
    }

    let library = innertube.get_library_full().await.map_err(|e| {
        format!(
            "Sesión verificada ({}), pero falló la importación: {e}",
            account.name
        )
    })?;

    Ok((account, library))
}

async fn start_oauth_web_login(
    client_id: &str,
    client_secret: &str,
    innertube: &InnerTubeClient,
    config: &Arc<RwLock<AppConfig>>,
    config_saver: &crate::config_saver::ConfigSaver,
) -> Result<
    (
        ytmd_core::AccountInfo,
        ytmd_core::LibraryData,
        ytmd_core::OAuthTokens,
    ),
    String,
> {
    let start_epoch = innertube.auth_epoch();
    let tokens = ytmd_innertube::oauth::run_local_oauth_flow(
        innertube.http_client(),
        client_id,
        client_secret,
        crate::ui::open_url_in_browser,
    )
    .await
    .map_err(|e| e.to_string())?;

    if innertube.auth_epoch() != start_epoch {
        return Err("La sesión cambió durante el flujo OAuth.".to_string());
    }

    let state = ytmd_innertube::oauth::OAuthState {
        client_id: client_id.trim().to_string(),
        client_secret: client_secret.trim().to_string(),
        tokens: tokens.clone(),
    };
    innertube.set_oauth_state(Some(state)).await;
    let committed_epoch = innertube.auth_epoch();

    let snapshot = {
        let mut cfg = config.write().await;
        cfg.auth.oauth_client_id = client_id.trim().to_string();
        cfg.auth.oauth_client_secret = client_secret.trim().to_string();
        cfg.auth.oauth_access_token = Some(tokens.access_token.clone());
        cfg.auth.oauth_refresh_token = tokens.refresh_token.clone();
        cfg.auth.oauth_expires_at = Some(tokens.expires_at);
        cfg.clone()
    };
    if let Err(e) = config_saver
        .save_now_with_vault_for_epoch(snapshot, committed_epoch)
        .await
    {
        return Err(format!("Error al guardar: {e}"));
    }

    let account = innertube
        .get_account_info()
        .await
        .map_err(|e| format!("Error al obtener perfil: {e}"))?
        .unwrap_or(ytmd_core::AccountInfo {
            name: "Cuenta Google".to_string(),
            handle: None,
            avatar_url: None,
        });

    let library = innertube.get_library_full().await.map_err(|e| {
        format!(
            "Sesión iniciada ({}), error al importar biblioteca: {e}",
            account.name
        )
    })?;

    Ok((account, library, tokens))
}

fn format_audio_quality_label(mime_type: &str, bitrate: u64) -> String {
    let lower = mime_type.to_ascii_lowercase();
    let codec = if lower.contains("mp4a") || lower.contains("audio/mp4") || lower.contains("m4a") {
        "AAC"
    } else if lower.contains("opus") {
        "Opus"
    } else if lower.contains("vorbis") || lower.contains("webm") {
        "WebM"
    } else if lower.contains("flac") {
        "FLAC"
    } else if lower.starts_with("video/") {
        "MP4"
    } else {
        "Audio"
    };
    if bitrate >= 1000 {
        let kbps = (bitrate + 500) / 1000;
        format!("{kbps}k {codec}")
    } else {
        codec.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
async fn play_video_internal(
    video_id: &str,
    playlist_id: Option<String>,
    replace_queue: bool,
    store: &PlayerStateStore,
    innertube: &InnerTubeClient,
    audio: &AudioEngine,
    config: &Arc<RwLock<AppConfig>>,
    config_saver: &crate::config_saver::ConfigSaver,
    last_video_stream: &VideoStreamCache,
    active_sponsor_segments: &Arc<RwLock<Vec<SponsorSegment>>>,
) -> bool {
    info!(video_id, "Resolving audio stream and metadata");
    store.set_track_state(VideoState::Buffering).await;
    active_sponsor_segments.write().await.clear();
    store.emit(PlayerEvent::SponsorSegmentsLoaded(Vec::new()));
    store.emit(PlayerEvent::SyncedLyricsAvailable(None));

    let (downloads_dir, use_lrclib, use_sponsorblock, use_prefetch, crossfade_secs, smart_mix_cfg) = {
        let cfg = config.read().await;
        (
            cfg.downloads_dir_path(),
            cfg.lyrics.use_lrclib,
            cfg.playback.sponsorblock_enabled,
            cfg.playback.gapless_prefetch,
            cfg.playback.crossfade_secs,
            cfg.smart_mix,
        )
    };

    let dm = DownloadManager::new(downloads_dir.clone());
    let id = video_id.to_owned();
    let offline_track =
        tokio::task::spawn_blocking(move || dm.list().into_iter().find(|t| t.video_id == id))
            .await
            .ok()
            .flatten();
    let offline_path = offline_track
        .as_ref()
        .map(|t| std::path::PathBuf::from(&t.file_path));

    let prepared = if use_prefetch && offline_path.is_none() {
        innertube.take_next(video_id).await
    } else {
        None
    };
    let resolved_stream = if offline_path.is_some() || prepared.is_some() {
        prepared
    } else {
        match innertube.resolve_audio_stream(video_id).await {
            Ok(s) => Some(s),
            Err(e) => {
                error!(video_id, error = %e, "Failed to resolve audio stream");
                store.set_track_state(VideoState::Paused).await;
                store.emit(PlayerEvent::Error(format!(
                    "No se pudo reproducir ({video_id}): {e}"
                )));
                return false;
            }
        }
    };

    if let Some(ref stream) = resolved_stream {
        if stream.mime_type.starts_with("video/") {
            *last_video_stream.write().await = Some((
                video_id.to_string(),
                stream.url.clone(),
                stream.user_agent.clone(),
            ));
        } else {
            *last_video_stream.write().await = None;
        }
    } else {
        *last_video_stream.write().await = None;
    }

    let existing_queue = store.get_state().await.queue;
    let queue_item = existing_queue
        .as_ref()
        .and_then(|q| q.items.iter().find(|i| i.video_id == video_id).cloned());

    let title = resolved_stream
        .as_ref()
        .filter(|s| !s.title.is_empty())
        .map(|s| s.title.clone())
        .or_else(|| offline_track.as_ref().map(|t| t.title.clone()))
        .or_else(|| queue_item.as_ref().map(|i| i.title.clone()))
        .unwrap_or_else(|| "Sin título".to_string());

    let author = resolved_stream
        .as_ref()
        .filter(|s| !s.author.is_empty())
        .map(|s| s.author.clone())
        .or_else(|| offline_track.as_ref().map(|t| t.author.clone()))
        .or_else(|| queue_item.as_ref().map(|i| i.author.clone()))
        .unwrap_or_else(|| "Artista desconocido".to_string());

    let album = offline_track
        .as_ref()
        .and_then(|t| t.album.clone())
        .or_else(|| queue_item.as_ref().and_then(|i| i.album.clone()));

    let duration_seconds = resolved_stream
        .as_ref()
        .map(|s| s.duration_seconds)
        .filter(|&d| d > 0)
        .or_else(|| offline_track.as_ref().map(|t| t.duration_seconds))
        .or_else(|| queue_item.as_ref().map(|i| i.duration_seconds))
        .unwrap_or(0);

    let thumbnails: Vec<Thumbnail> = resolved_stream
        .as_ref()
        .filter(|s| !s.thumbnails.is_empty())
        .map(|s| s.thumbnails.clone())
        .or_else(|| {
            offline_track
                .as_ref()
                .and_then(|t| t.thumbnail_url.clone())
                .map(|url| {
                    vec![Thumbnail {
                        url,
                        width: 544,
                        height: 544,
                    }]
                })
        })
        .or_else(|| queue_item.as_ref().map(|i| i.thumbnails.clone()))
        .unwrap_or_default();

    let channel_id = resolved_stream
        .as_ref()
        .map(|s| s.channel_id.clone())
        .unwrap_or_default();

    let details = VideoDetails {
        album: album.clone(),
        album_id: None,
        author: author.clone(),
        channel_id,
        duration_seconds,
        thumbnails,
        title: title.clone(),
        id: video_id.to_string(),
        like_status: LikeStatus::Unknown,
        video_type: VideoType::MusicAudio,
        is_live: false,
    };

    let current_state = store.get_state().await;
    let existing_pos = current_state.queue.as_ref().and_then(|q| {
        if q.items
            .get(q.selected_item_index)
            .is_some_and(|item| item.video_id == video_id)
        {
            Some(q.selected_item_index)
        } else {
            q.items.iter().position(|i| i.video_id == video_id)
        }
    });
    let same_playlist = current_state.playlist_id == playlist_id;

    let current_queue_item = PlayerQueueItem {
        thumbnails: details.thumbnails.clone(),
        title: details.title.clone(),
        author: details.author.clone(),
        duration: format!(
            "{}:{:02}",
            details.duration_seconds / 60,
            details.duration_seconds % 60
        ),
        duration_seconds: details.duration_seconds,
        selected: true,
        video_id: details.id.clone(),
        album: details.album.clone(),
        album_id: details.album_id.clone(),
        channel_id: Some(details.channel_id.clone()),
        counterparts: None,
    };

    store.set_track(details, playlist_id.clone()).await;

    let mut should_fetch_queue = false;
    if replace_queue {
        if let (true, Some(pos)) = (same_playlist, existing_pos) {
            store.select_queue_index(pos).await;
        } else {
            store
                .set_queue_items(vec![current_queue_item.clone()], 0)
                .await;
            should_fetch_queue = true;
        }
    } else if current_state
        .queue
        .as_ref()
        .map(|q| q.items.is_empty())
        .unwrap_or(true)
    {
        should_fetch_queue = true;
    }

    let (cfg_volume, cfg_muted, ratio_volume, snapshot_to_save) = {
        let mut cfg = config.write().await;
        let snap = if cfg.private_listening {
            None
        } else {
            if cfg.state.last_video_id.as_deref() != Some(video_id) {
                cfg.state.last_position_secs = 0.0;
            }
            cfg.state.last_video_id = Some(video_id.to_string());
            cfg.state.last_playlist_id = playlist_id.clone();
            Some(cfg.clone())
        };
        (
            cfg.state.volume,
            cfg.state.muted,
            cfg.playback.ratio_volume,
            snap,
        )
    };
    if let Some(snap) = snapshot_to_save {
        config_saver.schedule_save(snap);
    }
    let amplitude = volume_to_amplitude(cfg_volume, ratio_volume);
    if let Some(local_path) = offline_path {
        info!(video_id, path = %local_path.display(), "Playing track from offline downloads");
        store.set_audio_quality(Some("Offline".to_string())).await;
        audio.load_file_and_play(local_path, amplitude, cfg_muted);
    } else if let Some(stream) = resolved_stream {
        let quality_label = format_audio_quality_label(&stream.mime_type, stream.bitrate);
        store.set_audio_quality(Some(quality_label)).await;
        audio.load_and_play_with_id(
            Some(video_id.to_string()),
            stream.url,
            stream.mime_type,
            stream.user_agent,
            stream.content_length,
            amplitude,
            cfg_muted,
        );
    }

    spawn_track_enrichment(
        innertube.clone(),
        store.clone(),
        active_sponsor_segments.clone(),
        video_id.to_string(),
        title.clone(),
        author.clone(),
        album.clone(),
        duration_seconds,
        use_sponsorblock,
        use_lrclib,
    );

    // Fetch watch queue, likeStatus & InnerTube fallback lyrics in background
    let (innertube, store, audio, vid) = (
        innertube.clone(),
        store.clone(),
        audio.clone(),
        video_id.to_owned(),
    );
    tokio::spawn(async move {
        let video_id = vid.as_str();
        let result = innertube
            .get_watch_queue(Some(video_id), playlist_id.as_deref())
            .await;
        if store
            .get_state()
            .await
            .video_details
            .is_none_or(|v| v.id != video_id)
        {
            return;
        }
        match result {
            Ok((mut items, lyrics_id, like_status)) => {
                if let Some(status) = like_status {
                    let current_details = store.get_state().await.video_details;
                    if let Some(details) = current_details {
                        if details.id == video_id && details.like_status == LikeStatus::Unknown {
                            store.set_like_status(status).await;
                        }
                    }
                }
                if should_fetch_queue && !items.is_empty() {
                    let selected_idx = match items.iter().position(|i| i.video_id == video_id) {
                        Some(pos) => pos,
                        None => {
                            items.insert(0, current_queue_item.clone());
                            0
                        }
                    };
                    store.set_queue_items(items, selected_idx).await;
                }
                if let Some(bid) = lyrics_id {
                    let lyrics_client = innertube.clone();
                    let store = store.clone();
                    let video_id = video_id.to_owned();
                    tokio::spawn(async move {
                        if let Ok(lyrics) = lyrics_client.get_lyrics(&bid).await {
                            if store
                                .get_state()
                                .await
                                .video_details
                                .is_some_and(|v| v.id == video_id)
                            {
                                store.emit(PlayerEvent::LyricsAvailable(lyrics));
                            }
                        }
                    });
                } else {
                    store.emit(PlayerEvent::LyricsAvailable(None));
                }
            }
            Err(e) => {
                warn!("Failed to fetch watch queue: {e}");
            }
        }

        // Background task 3: Prefetch & gapless stage next track in queue
        if use_prefetch {
            spawn_next_prefetch_and_gapless(
                innertube.clone(),
                store.clone(),
                audio.clone(),
                video_id.to_owned(),
                downloads_dir,
                crossfade_secs <= 0.05 && !smart_mix_cfg,
            );
        }
    });
    true
}

#[allow(clippy::too_many_arguments)]
fn spawn_track_enrichment(
    innertube: InnerTubeClient,
    store: PlayerStateStore,
    active_sponsor_segments: Arc<RwLock<Vec<SponsorSegment>>>,
    vid: String,
    title: String,
    author: String,
    album: Option<String>,
    duration_seconds: u64,
    use_sponsorblock: bool,
    use_lrclib: bool,
) {
    if use_sponsorblock {
        let http = innertube.http_client().clone();
        let vid_sb = vid.clone();
        let seg_store = active_sponsor_segments;
        let st_store = store.clone();
        tokio::spawn(async move {
            let segs = sponsorblock::fetch_sponsor_segments(&http, &vid_sb).await;
            let cur_id = st_store
                .get_state()
                .await
                .video_details
                .map(|v| v.id)
                .unwrap_or_default();
            if cur_id == vid_sb {
                *seg_store.write().await = segs.clone();
                st_store.emit(PlayerEvent::SponsorSegmentsLoaded(segs));
            }
        });
    }

    if use_lrclib {
        let http = innertube.http_client().clone();
        let st_store = store;
        tokio::spawn(async move {
            if let Some(synced) = lyrics_client::fetch_lrclib_lyrics(
                &http,
                &vid,
                &title,
                &author,
                album.as_deref(),
                duration_seconds,
            )
            .await
            {
                let cur_id = st_store
                    .get_state()
                    .await
                    .video_details
                    .map(|v| v.id)
                    .unwrap_or_default();
                if cur_id == vid {
                    st_store.emit(PlayerEvent::SyncedLyricsAvailable(Some(synced)));
                }
            }
        });
    }
}

fn spawn_next_prefetch_and_gapless(
    innertube: InnerTubeClient,
    store: PlayerStateStore,
    audio: AudioEngine,
    current_id: String,
    downloads_dir: std::path::PathBuf,
    allow_gapless_stage: bool,
) {
    tokio::spawn(async move {
        let initial_queue_rev = store.queue_revision();
        let initial_audio_gen = audio.status().generation;
        let Some(next_idx) = store.next_index(false).await else {
            return;
        };
        let Some(next_item) = store
            .get_state()
            .await
            .queue
            .and_then(|q| q.items.get(next_idx).cloned())
        else {
            return;
        };
        let next_vid = next_item.video_id;
        if next_vid == current_id {
            return;
        }

        if allow_gapless_stage {
            let dm = DownloadManager::new(downloads_dir);
            let next_vid_dl = next_vid.clone();
            let offline_path = tokio::task::spawn_blocking(move || {
                dm.list()
                    .into_iter()
                    .find(|t| t.video_id == next_vid_dl)
                    .map(|t| std::path::PathBuf::from(&t.file_path))
            })
            .await
            .ok()
            .flatten();
            if let Some(path) = offline_path {
                let state = store.get_state().await;
                if state.track_state != VideoState::Unknown
                    && store.queue_revision() == initial_queue_rev
                    && audio.status().generation == initial_audio_gen
                    && store.next_index(false).await == Some(next_idx)
                    && state.video_details.is_some_and(|v| v.id == current_id)
                    && state
                        .queue
                        .as_ref()
                        .and_then(|q| q.items.get(next_idx))
                        .is_some_and(|v| v.video_id == next_vid)
                {
                    audio.stage_gapless_file(next_vid, path);
                }
                return;
            }
        }

        if let Ok(stream) = innertube.resolve_audio_stream(&next_vid).await {
            let state = store.get_state().await;
            if state.track_state == VideoState::Unknown
                || store.queue_revision() != initial_queue_rev
                || audio.status().generation != initial_audio_gen
                || store.next_index(false).await != Some(next_idx)
                || state.video_details.is_none_or(|v| v.id != current_id)
                || state
                    .queue
                    .as_ref()
                    .and_then(|q| q.items.get(next_idx))
                    .is_none_or(|v| v.video_id != next_vid)
            {
                return;
            }
            innertube
                .remember_next(next_vid.clone(), stream.clone())
                .await;
            audio.prefetch(
                next_vid.clone(),
                stream.url.clone(),
                stream.mime_type.clone(),
                stream.user_agent.clone(),
                stream.content_length,
            );
            if allow_gapless_stage {
                audio.stage_gapless_next(
                    next_vid,
                    stream.url,
                    stream.mime_type,
                    stream.user_agent,
                    stream.content_length,
                );
            }
        }
    });
}

fn merge_preferences_preserving_live_auth(target: &mut AppConfig, live: &AppConfig) {
    target.state = live.state.clone();
    target
        .integrations
        .companion_auth_tokens
        .clone_from(&live.integrations.companion_auth_tokens);
    // Never let a stale UI snapshot overwrite live refreshed tokens or resurrect logged-out creds.
    target
        .auth
        .youtube_cookie
        .clone_from(&live.auth.youtube_cookie);
    target
        .auth
        .oauth_access_token
        .clone_from(&live.auth.oauth_access_token);
    target
        .auth
        .oauth_refresh_token
        .clone_from(&live.auth.oauth_refresh_token);
    target.auth.oauth_expires_at = live.auth.oauth_expires_at;
}

#[derive(Default)]
struct StreamRecoveryBudget {
    track_gen: u64,
    attempts: u8,
    last_attempt: Option<Instant>,
}

impl StreamRecoveryBudget {
    const MAX_ATTEMPTS_PER_TRACK: u8 = 3;
    const COOLDOWN: Duration = Duration::from_secs(2);

    fn reset_for_new_track(&mut self) {
        self.track_gen = self.track_gen.wrapping_add(1);
        self.attempts = 0;
        self.last_attempt = None;
    }

    fn try_consume(&mut self, now: Instant) -> bool {
        if self.attempts >= Self::MAX_ATTEMPTS_PER_TRACK {
            return false;
        }
        if let Some(prev) = self.last_attempt {
            if now.duration_since(prev) < Self::COOLDOWN {
                return false;
            }
        }
        self.attempts += 1;
        self.last_attempt = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_recovery_budget_enforces_per_generation_limit_and_cooldown() {
        let mut budget = StreamRecoveryBudget::default();
        let t0 = Instant::now();

        assert!(budget.try_consume(t0));
        // Cooldown blocks immediate retry.
        assert!(!budget.try_consume(t0 + Duration::from_millis(500)));
        assert!(budget.try_consume(t0 + Duration::from_secs(2)));
        assert!(budget.try_consume(t0 + Duration::from_secs(4)));
        // 4th attempt in the same generation is rejected.
        assert!(!budget.try_consume(t0 + Duration::from_secs(10)));

        // New track generation resets the budget.
        budget.reset_for_new_track();
        assert!(budget.try_consume(t0 + Duration::from_secs(10)));
    }

    #[test]
    fn apply_preferences_preserves_live_oauth_and_cleared_logout_state() {
        let mut live = AppConfig::default();
        live.auth.oauth_access_token = Some("live_fresh_token".to_string());
        live.auth.oauth_refresh_token = Some("live_rt".to_string());
        live.auth.oauth_expires_at = Some(999_999);
        live.auth.youtube_cookie = None;

        let mut ui_snapshot = AppConfig::default();
        ui_snapshot.auth.oauth_access_token = Some("stale_ui_token".to_string());
        ui_snapshot.auth.youtube_cookie = Some("stale_cookie_should_not_resurrect".to_string());
        ui_snapshot.private_listening = true;

        merge_preferences_preserving_live_auth(&mut ui_snapshot, &live);
        assert_eq!(
            ui_snapshot.auth.oauth_access_token.as_deref(),
            Some("live_fresh_token")
        );
        assert_eq!(ui_snapshot.auth.youtube_cookie, None);
        assert!(ui_snapshot.private_listening);
    }
}
