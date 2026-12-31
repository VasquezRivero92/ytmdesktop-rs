#![cfg_attr(not(test), windows_subsystem = "windows")]

mod config_saver;
mod controller;
mod history;
mod image_cache;
mod ui;
mod updates;
mod video_player;

use anyhow::Result;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;
use tokio::sync::{mpsc, RwLock};
use tracing::info;
use ui::YtmdApp;
use ytmd_audio::AudioEngine;
use ytmd_core::{AppConfig, PendingAuthRequest, PlayerCommand, PlayerStateStore};
use ytmd_innertube::InnerTubeClient;
use ytmd_integrations::IntegrationManager;

fn load_app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../assets/icons/ytmd.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    })
}

fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    let handle = cc.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
        _ => None,
    }
}

fn parse_deep_link_video_id(args: &[String]) -> Option<String> {
    for arg in args.iter().skip(1) {
        if let Some(rest) = arg.strip_prefix("ytmd://play/") {
            let vid = rest.trim().trim_end_matches('/');
            if !vid.is_empty() {
                return Some(vid.to_string());
            }
        }
    }
    None
}

fn main() -> Result<()> {
    let _single_instance = match ytmd_integrations::taskbar::acquire_single_instance()? {
        Some(guard) => guard,
        None => return Ok(()),
    };

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args: Vec<String> = std::env::args().collect();
    let deep_link_video = parse_deep_link_video_id(&args);

    let load_outcome = AppConfig::load_with_recovery();
    let mut initial_config = load_outcome.config;
    ytmd_integrations::vault::hydrate_config_secrets(&mut initial_config);
    #[cfg(windows)]
    if AppConfig::default_config_path().exists() {
        // Early startup migration: runs synchronously before ConfigSaver is spawned.
        if let Err(e) = ytmd_integrations::vault::save_config_with_vault(&initial_config) {
            tracing::warn!(error = %e, "Failed initial vault config sync");
        }
    }
    if initial_config.auth.oauth_client_id.trim().is_empty() {
        if let Ok(env_id) = std::env::var("YTMD_OAUTH_CLIENT_ID") {
            initial_config.auth.oauth_client_id = env_id;
        }
    }
    if initial_config.auth.oauth_client_secret.trim().is_empty() {
        if let Ok(env_sec) = std::env::var("YTMD_OAUTH_CLIENT_SECRET") {
            initial_config.auth.oauth_client_secret = env_sec;
        }
    }

    let config = Arc::new(RwLock::new(initial_config.clone()));
    let store = PlayerStateStore::new(initial_config.state.volume, initial_config.state.muted);
    if let Some(warning) = load_outcome.warning {
        tracing::warn!("{warning}");
        store.emit(ytmd_core::PlayerEvent::Error(warning));
    }
    let innertube = InnerTubeClient::new_with_proxy(
        initial_config.auth.youtube_cookie.clone(),
        initial_config.network.proxy_url.as_deref(),
    )?;
    let audio = AudioEngine::new()?;
    audio.set_equalizer(
        initial_config.equalizer.enabled,
        initial_config.equalizer.bands_db,
    );
    audio.set_normalize_volume(initial_config.playback.normalize_volume);
    audio.set_skip_silence(initial_config.playback.skip_silence);
    audio.set_crossfade_secs(initial_config.playback.crossfade_secs);
    audio.set_speed(initial_config.playback.speed);
    if initial_config.playback.output_device.is_some() {
        audio.set_output_device(initial_config.playback.output_device.clone());
    }
    let ui_audio = audio.clone();

    let (cmd_tx, cmd_rx) = ytmd_core::player_command_channel(256, 64);
    let (auth_prompt_tx, auth_prompt_rx) = mpsc::channel::<PendingAuthRequest>(32);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .enable_all()
        .build()?;

    if initial_config.auth.has_oauth() && !initial_config.auth.oauth_client_id.trim().is_empty() {
        let state = ytmd_innertube::oauth::OAuthState {
            client_id: initial_config.auth.oauth_client_id.clone(),
            client_secret: initial_config.auth.oauth_client_secret.clone(),
            tokens: ytmd_core::OAuthTokens {
                access_token: initial_config
                    .auth
                    .oauth_access_token
                    .clone()
                    .unwrap_or_default(),
                refresh_token: initial_config.auth.oauth_refresh_token.clone(),
                expires_at: initial_config.auth.oauth_expires_at.unwrap_or(0),
            },
        };
        rt.block_on(innertube.set_oauth_state(Some(state)));
    }

    let config_saver = {
        let _guard = rt.enter();
        let it_epoch = innertube.clone();
        config_saver::ConfigSaver::spawn_default_with_epoch(
            store.clone(),
            Arc::new(move || it_epoch.auth_epoch()),
        )
    };
    let integrations = IntegrationManager::new(
        store.clone(),
        cmd_tx.clone(),
        auth_prompt_tx,
        config.clone(),
        Some(Arc::new(config_saver.clone())),
    );

    updates::check(rt.handle());
    let events_rx = store.subscribe();
    let _recorder = history::start(store.subscribe(), config.clone());
    if deep_link_video.is_none()
        && initial_config.playback.continue_where_you_left_off
        && !initial_config.private_listening
    {
        if let Ok(Some(queue)) = history::restore() {
            if Some(&queue.items[queue.selected_item_index].video_id)
                == initial_config.state.last_video_id.as_ref()
            {
                rt.block_on(store.update(|s| {
                    s.queue = Some(Arc::new(queue));
                    s.playlist_id = initial_config.state.last_playlist_id.clone();
                }));
            }
        }
    }
    let final_config = config.clone();
    let final_audio = audio.clone();
    let ctrl_cmd_tx = cmd_tx.clone();
    let ctrl_store = store.clone();
    let ctrl_cfg = config.clone();
    let ctrl_saver = config_saver.clone();
    rt.spawn(async move {
        controller::run_controller(
            cmd_rx,
            ctrl_cmd_tx,
            ctrl_store,
            innertube,
            audio,
            ctrl_cfg,
            ctrl_saver,
            integrations,
        )
        .await;
    });

    if let Some(vid) = deep_link_video {
        let _ = cmd_tx.send(PlayerCommand::PlayVideo {
            video_id: vid,
            playlist_id: None,
        });
    } else if initial_config.playback.continue_where_you_left_off
        && !initial_config.private_listening
    {
        if let Some(ref vid) = initial_config.state.last_video_id {
            info!(video_id = %vid, "Restoring last played track");
            let _ = cmd_tx.send(PlayerCommand::PlayVideo {
                video_id: vid.clone(),
                playlist_id: initial_config.state.last_playlist_id.clone(),
            });
            if initial_config.state.last_position_secs > 2.0 {
                let _ = cmd_tx.send(PlayerCommand::SeekTo(
                    initial_config.state.last_position_secs,
                ));
            }
            if initial_config.playback.continue_where_you_left_off_paused {
                let _ = cmd_tx.send(PlayerCommand::Pause);
            }
        }
    }

    let rt_handle = rt.handle().clone();

    let mut viewport = egui::ViewportBuilder::default()
        .with_decorations(!cfg!(windows))
        .with_transparent(true)
        .with_title("Youtube Music Desktop")
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([800.0, 600.0]);
    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    if initial_config.general.start_minimized {
        viewport = viewport.with_visible(false);
    }

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let ui_rt_handle = rt_handle.clone();
    eframe::run_native(
        "Youtube Music Desktop",
        native_options,
        Box::new(move |cc| {
            let hwnd = extract_hwnd(cc);
            Ok(Box::new(YtmdApp::new(
                &cc.egui_ctx,
                ui_rt_handle,
                cmd_tx,
                config,
                initial_config,
                events_rx,
                auth_prompt_rx,
                ui_audio,
                hwnd,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("eframe error: {e}"))?;
    let status = final_audio.status();
    let final_snapshot = {
        let mut final_cfg = final_config.blocking_write();
        if !final_cfg.private_listening && status.has_track && !status.is_finished {
            final_cfg.state.last_position_secs = status.position_secs;
        }
        final_cfg.clone()
    };
    if let Err(e) = config_saver.flush_blocking(
        &rt_handle,
        Some(final_snapshot),
        std::time::Duration::from_secs(5),
    ) {
        tracing::warn!(error = %e, "Failed to flush config on shutdown");
    }
    let _ = final_audio.shutdown();
    updates::install_if_requested()?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use ytmd_audio::decoder::open_decode_session;
    use ytmd_innertube::InnerTubeClient;

    #[test]
    #[ignore = "Requires live internet access to YouTube Music"]
    fn live_youtube_music_stream_decodes_pcm() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = InnerTubeClient::new(None).unwrap();

        for video_id in ["dQw4w9WgXcQ", "0azur7j0-Ho"] {
            let stream = rt.block_on(client.resolve_audio_stream(video_id)).unwrap();
            println!(
                "[{video_id}] Resolved stream: {} ({} bps)",
                stream.mime_type, stream.bitrate
            );

            let mut opened = open_decode_session(
                stream.url,
                stream.mime_type,
                stream.user_agent,
                stream.content_length,
            )
            .unwrap();
            let ch = opened.source.channel_count();
            let sr = opened.source.rate_hz();
            assert!(ch > 0);
            assert!(sr > 0);

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut non_zero = 0usize;
            let mut total_read = 0usize;
            while opened.control.position_secs() < 15.0 && std::time::Instant::now() < deadline {
                if let Some(s) = opened.source.next() {
                    total_read += 1;
                    if s.abs() > 1e-6 {
                        non_zero += 1;
                    }
                } else {
                    break;
                }
            }
            let pos_secs = opened.control.position_secs();
            let err = opened.control.last_error();
            let is_eof = opened.control.is_eof();
            // Test forward seek to 60s and backward seek to 15s
            opened.control.request_seek(60.0);
            let fwd_deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
            let mut fwd_non_zero = 0usize;
            while std::time::Instant::now() < fwd_deadline && fwd_non_zero < 1000 {
                if let Some(s) = opened.source.next() {
                    if s.abs() > 1e-6 {
                        fwd_non_zero += 1;
                    }
                } else {
                    break;
                }
            }
            let pos_fwd = opened.control.position_secs();
            let fwd_err = opened.control.last_error();
            let fwd_eof = opened.control.is_eof();
            assert!(
                pos_fwd >= 59.5,
                "Expected forward seek >= 59.5s, got {pos_fwd}"
            );
            assert!(
                fwd_non_zero > 0,
                "Expected audio after forward seek (err={fwd_err:?}, eof={fwd_eof}, pos={pos_fwd})"
            );

            opened.control.request_seek(15.0);
            let bwd_deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
            let mut bwd_non_zero = 0usize;
            while std::time::Instant::now() < bwd_deadline && bwd_non_zero < 1000 {
                if let Some(s) = opened.source.next() {
                    if s.abs() > 1e-6 {
                        bwd_non_zero += 1;
                    }
                } else {
                    break;
                }
            }
            let pos_bwd = opened.control.position_secs();
            let bwd_err = opened.control.last_error();
            let bwd_eof = opened.control.is_eof();
            assert!(
                (14.5..=20.0).contains(&pos_bwd),
                "Expected backward seek ~15s, got {pos_bwd}"
            );
            assert!(
                bwd_non_zero > 0,
                "Expected audio after backward seek (err={bwd_err:?}, eof={bwd_eof}, pos={pos_bwd})"
            );

            opened.control.request_seek(95.0);
            let past_1m_deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            let mut past_1m_non_zero = 0usize;
            while std::time::Instant::now() < past_1m_deadline && past_1m_non_zero < 1000 {
                if let Some(s) = opened.source.next() {
                    if s.abs() > 1e-6 {
                        past_1m_non_zero += 1;
                    }
                } else {
                    break;
                }
            }
            let pos_95 = opened.control.position_secs();
            let err_95 = opened.control.last_error();
            let eof_95 = opened.control.is_eof();
            assert!(
                pos_95 >= 94.5,
                "Expected seek past 1:04 (>= 94.5s), got {pos_95} (err={err_95:?}, eof={eof_95})"
            );
            assert!(
                past_1m_non_zero > 0,
                "Expected audio past 95s (err={err_95:?}, eof={eof_95}, pos={pos_95})"
            );
            assert!(
                err_95.is_none(),
                "Unexpected decode error at 95s for {video_id}: {err_95:?}"
            );
            assert!(!eof_95, "Unexpected premature EOF at 95s for {video_id}");

            opened.control.cancel();

            assert!(
                err.is_none(),
                "Unexpected decode error for {video_id}: {err:?}"
            );
            assert!(!is_eof, "Unexpected premature EOF for {video_id}");
            println!(
                "[{video_id}] Decoded {total_read} samples ({}Hz, {} ch), pos={pos_secs:.2}s, fwd={pos_fwd:.2}s, bwd={pos_bwd:.2}s, past1m={pos_95:.2}s",
                sr,
                ch,
            );
            assert!(
                pos_secs >= 15.0,
                "Expected position_secs >= 15.0, got {pos_secs}"
            );
            assert!(
                non_zero > 0,
                "Expected non-zero decoded PCM audio samples for {video_id}"
            );
        }
    }
}
