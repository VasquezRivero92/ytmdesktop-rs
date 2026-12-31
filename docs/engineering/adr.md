# Architecture Decision Records (ADR) — ytmdesktop-rs v5.1+

## ADR-001: Ring buffer PCM SPSC lock-free en ruta de audio
- **Decisión:** Mantener `pcm_ring_buffer` (`ytmd-audio/src/ring_buffer.rs`) basado en índices atómicos `Acquire`/`Release` sin mutex ni asignaciones en `PcmStreamSource::next`.
- **Motivo:** Evitar contención o bloqueos en el callback de audio real-time.

## ADR-002: Streaming HTTP largo con ventana deslizante y lectura paginada
- **Decisión:** `BufferedHttpStream` usa ventana deslizante (`base_offset`, máx. `12 MiB`) con expulsión frontal de bytes consumidos; `PagedStreamReader` usa caché LRU de 16 páginas de `256 KiB` (`4 MiB`) y soporta longitud desconocida.
- **Motivo:** Eliminar falsos EOF en pistas >12 MiB manteniendo memoria estrictamente acotada.

## ADR-003: Gapless lock-free vía `GaplessSlot`
- **Decisión:** Reemplazar `Mutex::try_lock` en `GaplessChainSource` por `GaplessSlot` (`crossbeam_channel::bounded(1)`) e integrarlo en `AudioEngine` + `controller.rs`.
- **Motivo:** Evitar falsos EOF por contención en el callback de audio y asegurar actualización única de metadatos sin doble `Next`.

## ADR-004: Escritor único serializado (`ConfigSaver`)
- **Decisión:** Enrutar todas las escrituras de `AppConfig` y bóveda a través de `ConfigSaver` (`mpsc(128)` con revisiones monotónicas y `flush_blocking` al salir).
- **Motivo:** Eliminar carreras entre escrituras de debounce, cambios de preferencias, OAuth refresh y cierre de aplicación.

## ADR-005: Canales acotados con prioridad crítica y latest-wins
- **Decisión:** Separar colas crítica (`64`) y normal (`256`) con `CRITICAL_BURST_LIMIT = 8` en `PlayerCommandSender`/`Receiver` y `AudioEngine`, más `LatestAudioControls` para volumen y seek.
- **Motivo:** Garantizar entrega de `Stop`/`Pause`/`Mute` bajo saturación sin inanición de comandos normales.
