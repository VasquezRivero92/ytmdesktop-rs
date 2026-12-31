# Inventario de arquitectura, invariantes y presupuestos — ytmdesktop-rs

**Base:** `v5.1.0-work` (derivado de `v5.0.0` `adf8eec`)

## 1. Flujo principal de datos

```text
UI / OS Integrations (Tray, Taskbar, SMTC, Hotkeys, Companion API v1)
   │  PlayerCommandSender (normal=256, critical=64, fairness burst=8)
   ▼
Controller (crates/ytmd-app/src/controller.rs)
   ├──▶ AudioEngine (crates/ytmd-audio) ──▶ Rodio/CPAL Sink + GaplessChainSource + DspSource
   ├──▶ InnerTubeClient (crates/ytmd-innertube) ──▶ HTTPS YouTube Music / OAuth / Downloads
   ├──▶ ConfigSaver (crates/ytmd-app/src/config_saver.rs) ──▶ Credential Manager + config.json
   └──▶ PlayerStateStore (crates/ytmd-core) ──▶ broadcast<PlayerEvent> ──▶ UI / Companion WS
```

## 2. Propiedad de recursos

| Recurso | Propietario único | Política / Límite |
|---|---|---|
| Comandos de reproducción | `PlayerCommandSender` / `PlayerCommandReceiver` | Cola normal `256`, cola crítica `64`, `CRITICAL_BURST_LIMIT = 8`. |
| Comandos de audio | `AudioEngine` | Críticos `64`, normales `256`, `LatestAudioControls` (volume/seek latest-wins). |
| Sesiones de decodificación | `SessionCoordinator` (`ytmd-audio`) | Máximo 1 `OpeningSession`, 1 `Active`, 1 `FadingOutBranch`, 1 `GaplessSlot` staged. |
| Buffer PCM | `pcm_ring_buffer` (`ytmd-audio`) | SPSC lock-free sin bloqueo ni asignación en callback. |
| Streaming HTTP | `BufferedHttpStream` / `PagedStreamReader` | Ventana deslizante `12 MiB` (`MAX_BUFFERED_STREAM_BYTES`) o caché paginada `16 * 256 KiB = 4 MiB`; sin falso EOF. |
| Configuración y secretos | `ConfigSaver` + `vault::sync_vault_secrets` | Escritor único serializado `mpsc(128)`, revisiones monotónicas, flush síncrono al cierre. |
| OAuth y sesión | `InnerTubeClient` (`auth_epoch` + `refresh_lock`) | Single-flight refresh; `auth_epoch` invalida refreshes obsoletos tras logout/cambio de cuenta. |
| Control remoto LAN | `CompanionSharedState` (`api_v1.rs`) | `MAX_HTTP_BODY_BYTES = 64 KiB`, `MAX_WS_CONNECTIONS = 16`, `MAX_TEMP_CODES = 64`, `MAX_PENDING_AUTH_PROMPTS = 8`, `REQUEST_CODE_COOLDOWN = 2s`. |
| Descargas offline | `DownloadManager` (`downloads.rs`) | `INDEX_LOCK`, `InFlightDownloadGuard` por `video_id`, `MAX_DOWNLOAD_BYTES = 250 MiB`, backup `downloads_index.json.bak`. |
| Proxy local de video | `RangeProxy` (`video_player.rs`) | Bind exclusivo `127.0.0.1:0`, `MAX_PROXY_CONNECTIONS = 8`, `MAX_PROXY_HEADERS = 32`, `MAX_PROXY_HEADER_LINE_BYTES = 4096`, `join` en `Drop`. |

## 3. Invariantes verificables

1. **Generación vigente:** Ningún resultado obsoleto de apertura, gapless, like o refresh OAuth puede mutar el estado de una sesión posterior.
2. **Cancelación completa:** Todo `Stop`, `Shutdown` o reemplazo cancela `OpeningSession`, `Active`, `FadingOut`, `GaplessSlot` y `PrefetchedTrack`.
3. **Sin falso EOF ni truncamiento silencioso:** Los streams mayores a `12 MiB` avanzan la ventana deslizante o leen por páginas hasta el EOF real.
4. **Entrega de comandos críticos:** La saturación de la cola normal nunca bloquea ni descarta `Play`, `Pause`, `Stop`, `Mute` o `SetOutputDevice`.
5. **Autoridad única de persistencia:** Toda escritura de `AppConfig` y bóveda pasa por `ConfigSaver` con orden monotónico; `private_listening` suprime persistencia de posición e integraciones externas.
6. **Sin secretos en disco ni logs:** Tokens y cookies llevan `#[serde(skip_serializing)]`, viven en Credential Manager y las URLs firmadas se redactan en errores.

## 4. Matriz Riesgo → Código → Prueba → Gate

| Riesgo | Implementación | Prueba automatizada | Gate |
|---|---|---|---|
| Cancelación prematura de crossfade | `SessionCoordinator` (`ytmd-audio/src/lib.rs`) | `session_lifecycle_crossfade_a_to_b_*`, `session_coordinator_1000_seeded_sequences_*` | `G51` / `V52-01` |
| Truncamiento de audio > 12 MiB | `BufferedHttpStream`, `PagedStreamReader` (`stream_source.rs`) | `buffered_stream_respects_ram_budget_cap_without_truncating`, `paged_reader_20mib_*` | `G51` / `V52-06` |
| Inanición de `Stop`/`Pause`/`Mute` | `player_command_channel`, `AudioEngine` | `saturated_normal_queue_*`, `audio_engine_coalesces_1000_*` | `G51` / `V52-07` |
| Huecos o doble `Next` en gapless | `GaplessSlot`, `GaplessChainSource`, `controller.rs` | `gapless_chain_44100_*`, `gapless_engine_queues_and_drains_*` | `G51` / `V52-08` |
| Corrupción o carrera en `config.json` | `ConfigSaver` (`config_saver.rs`), `vault.rs` | `config_saver_discards_stale_revision_*`, `config_saver_flush_*` | `G51` / `V52-09` |
| Resurrección de OAuth tras logout | `InnerTubeClient::auth_epoch`, `merge_preferences_preserving_live_auth` | `oauth_refresh_hook_receives_epoch_and_skips_after_account_switch`, `apply_preferences_preserves_live_oauth_*` | `G51` / `V52-13` |
| DoS en Companion LAN / Video Proxy | `api_v1.rs`, `video_player.rs` | `ws_realtime_enforces_max_connections_limit`, `range_proxy_enforces_max_concurrent_connections_*` | `G51` / `V52-13` |
