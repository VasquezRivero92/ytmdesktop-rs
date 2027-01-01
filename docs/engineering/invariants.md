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
| Buffer PCM | `pcm_ring_buffer` (`ytmd-audio`) | SPSC con índices atómicos. La implementación de producción se comparte con los modelos de Loom y Miri en `tests/pcm-model`. El productor publica fotogramas completos y marca el límite de cada búsqueda. |
| Streaming HTTP | `BufferedHttpStream` / `PagedStreamReader` | Ventana deslizante `12 MiB` (`MAX_BUFFERED_STREAM_BYTES`) o caché paginada `16 * 256 KiB = 4 MiB`; lectura cancelable durante cabeceras y cuerpo con sondeo cada 25 ms. |
| Configuración y secretos | `ConfigSaver` + `vault::sync_vault_secrets` | Escritor único serializado `mpsc(128)`, revisión asignada al preparar la escritura bajo el bloqueo del estado. La espera de capacidad y confirmación comparte un plazo. |
| OAuth y sesión | `InnerTubeClient` (`auth_epoch` + `refresh_lock`) | Single-flight refresh; `auth_epoch` invalida refreshes obsoletos tras logout/cambio de cuenta. |
| Control remoto LAN | `CompanionSharedState` (`api_v1.rs`) | `MAX_HTTP_BODY_BYTES = 64 KiB`, `MAX_WS_CONNECTIONS = 16`, `MAX_TEMP_CODES = 64`, `MAX_PENDING_AUTH_PROMPTS = 8`, `REQUEST_CODE_COOLDOWN = 2s`. |
| Descargas offline | `DownloadManager` (`downloads.rs`) | `INDEX_LOCK`, `InFlightDownloadGuard` por `video_id`, `MAX_DOWNLOAD_BYTES = 250 MiB`, backup `downloads_index.json.bak`. |
| Proxy local de video | `RangeProxy` (`video_player.rs`) | Bind exclusivo `127.0.0.1:0`, `MAX_PROXY_CONNECTIONS = 8`, `MAX_PROXY_HEADERS = 32`, `MAX_PROXY_HEADER_LINE_BYTES = 4096`, `join` en `Drop`. |

## 3. Invariantes verificables

1. **Transiciones de pista.** La instancia se identifica por la posición dentro de una revisión de cola. El token conserva también la generación y la época de invalidación del motor. Al reordenar la cola, sustituir la reproducción o buscar dentro de la pista se invalidan las transiciones pendientes. Una promoción publica selección, metadatos y posición juntos y conserva la pausa. El motor recibe el búfer anterior con la notificación de transición y libera sus recursos en el hilo de control. Si el audio avanzó y el estado rechaza la transición de la generación vigente, se ordena detener el audio y se marca el estado como desconocido.
2. **Generación vigente:** Ningún resultado obsoleto de apertura, gapless, like o refresh OAuth puede mutar el estado de una sesión posterior.
3. **Cancelación completa:** Todo `Stop`, `Shutdown` o reemplazo cancela `OpeningSession`, `Active`, `FadingOut`, `GaplessSlot` y `PrefetchedTrack`.
4. **Sin falso EOF ni truncamiento silencioso:** Los streams mayores a `12 MiB` avanzan la ventana deslizante o leen por páginas hasta el EOF real.
5. **Entrega de comandos críticos:** La saturación de la cola normal nunca bloquea ni descarta `Play`, `Pause`, `Stop`, `Mute` o `SetOutputDevice`.
6. **Autoridad única de persistencia:** Toda escritura de `AppConfig` y bóveda pasa por `ConfigSaver` con orden monotónico; `private_listening` suprime persistencia de posición e integraciones externas.
7. **Sin secretos en disco ni logs:** Tokens y cookies llevan `#[serde(skip_serializing)]`, viven en Credential Manager y las URLs firmadas se redactan en errores.

## 4. Matriz Riesgo → Código → Prueba → Gate

| Riesgo | Implementación | Prueba automatizada | Gate |
|---|---|---|---|
| Cancelación prematura de crossfade | `SessionCoordinator` (`ytmd-audio/src/lib.rs`) | `session_lifecycle_crossfade_a_to_b_*`, `session_coordinator_1000_seeded_sequences_*` | `G51` / `V52-01` |
| Truncamiento de audio > 12 MiB | `BufferedHttpStream`, `PagedStreamReader` (`stream_source.rs`) | `buffered_stream_100_mib_preserves_bytes_with_bounded_window`, `paged_reader_20mib_*` | `G51` / `V52-06` |
| Inanición de `Stop`/`Pause`/`Mute` | `player_command_channel`, `AudioEngine` | `saturated_normal_queue_*`, `audio_engine_coalesces_1000_*` | `G51` / `V52-07` |
| Huecos o doble `Next` en gapless | `GaplessSlot`, `GaplessChainSource`, `controller.rs` | `gapless_chain_44100_*`, `gapless_engine_queues_and_drains_*` | `G51` / `V52-08` |
| Corrupción o carrera en `config.json` | `ConfigSaver` (`config_saver.rs`), `vault.rs` | `config_saver_discards_stale_revision_*`, `newer_debounced_save_survives_older_immediate_save`, `flush_deadline_includes_backpressure` | `G51` / `V52-09` |
| Resurrección de OAuth tras logout | `InnerTubeClient::auth_epoch`, `merge_preferences_preserving_live_auth` | `oauth_refresh_hook_receives_epoch_and_skips_after_account_switch`, `apply_preferences_preserves_live_oauth_*` | `G51` / `V52-13` |
| DoS en Companion LAN / Video Proxy | `api_v1.rs`, `video_player.rs` | `ws_realtime_enforces_max_connections_limit`, `range_proxy_enforces_max_concurrent_connections_*` | `G51` / `V52-13` |

## 5. Límites de red

El transporte de rangos comparte un reactor Tokio entre trabajadores síncronos. Las peticiones conservan el plazo de 20 s y el límite por respuesta de 2 MiB. El lector rechaza un bloque que excede la longitud esperada antes de copiarlo. En el proxy, una escritura que se atasca puede revisarse cada 250 ms y el presupuesto sin progreso es de 10 s.

En InnerTube, las respuestas de las solicitudes POST se limitan a 8 MiB incluso sin `Content-Length`. El cliente comparte el estado de reintentos por URL base y endpoint. Después de tres operaciones fallidas por red o servidor, espera 15 s y permite una sola solicitud de recuperación. Los errores 429 y los 5xx con `Retry-After` superior a 5 s pueden abrir la pausa antes. El intervalo de pausa indicado por el servidor se limita a 300 s. El cierre de una solicitud de recuperación libera el permiso.

## 6. Comprobación silenciosa del procesamiento de audio

- En una búsqueda, el productor publica el cursor que separa las muestras anteriores de las nuevas. El consumidor descarta hasta ese cursor aunque el decodificador ya haya escrito datos de la nueva posición. El modelo `seek_boundary_survives_wrap_and_concurrent_publication` comprueba el desbordamiento del contador y la publicación concurrente.
- La omisión de silencio lee fotogramas intercalados completos y respeta la posición de cada canal. Los ceros por falta de datos se contabilizan aparte. El análisis visual reserva su historial antes del primer bloque.
- La duración de los fundidos usa fotogramas completos. Las muestras parciales se acumulan para la siguiente actualización. `ten_second_crossfade_keeps_partial_frames_between_updates` comprueba las dos curvas de ganancia a 44,1 kHz con dos canales y 48 kHz con seis canales.
- `silent_callback` mide bloques de 480 fotogramas estéreo a 48 kHz con ecualización, normalización, detección de silencio y visualizador activos. Se verifican el recuento exacto de muestras, la ausencia de asignaciones y liberaciones en los bloques y el traspaso correcto del búfer en una transición válida. El tiempo medido excluye la carga del productor, el sistema operativo de audio y el hardware.
- La prueba de remuestreo de Rodio comprueba ambos sentidos entre 44,1 y 48 kHz. El error cuadrático medio expresado como raíz debe ser inferior a 0,001 de escala completa. La duración admite dos fotogramas de diferencia. El canal en silencio permanece a cero.
