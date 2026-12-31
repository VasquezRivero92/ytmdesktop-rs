# Estado maestro de ingeniería — ytmdesktop-rs v5.1.0 → v5.3.0

**Rama:** `v5.1.0-work` (derivada de `v5.0.0` `adf8eecfe2f9e68dca2e0abcc46095ffc80cc976`)  
**Política:** Sin push a `main` ni publicación de release sin aprobación del propietario.

## 1. Fase v5.1.0 (`V51-00` .. `V51-13`)

| ID | Estado | SHA | Evidencia / Artefacto | Pendiente / N/D físico |
|---|---|---|---|---|
| V51-00 | `validado` | `70da2e1` | [docs/v5.1.0-baseline.md](../../docs/v5.1.0-baseline.md) | Mediciones físicas de runtime en V53. |
| V51-01 | `implementado` | `4088e19` | `SessionCoordinator` en `ytmd-audio/src/lib.rs` (3 tests) | Crossfade acústico físico de 10s en Windows. |
| V51-02 | `validado` | `08aacd7` | Ventana deslizante + `PagedStreamReader` (tests 20 MiB) | Stream real en vivo. |
| V51-03 | `implementado` | `9912c6f` | `PlayerCommandSender`/`Receiver` + `AudioEngine` prioritario + HTTP 429/503 | p95 UI/aceptación en hardware físico. |
| V51-04 | `implementado` | `6855454` | `GaplessSlot` lock-free + `GaplessChainSource` en producción + `controller.rs` | Loopback WASAPI físico en Windows. |
| V51-05 | `implementado` | `0cb37a6` | Sondeo `Sink::try_new` + fingerprint + `StreamRecoveryBudget` + `shutdown()` | 50 ciclos físicos USB/BT/HDMI en Windows. |
| V51-06 | `validado` | `c182a18` | `ConfigSaver` escritor único serializado + revisiones monotónicas + `flush_blocking` | Ninguno en lógica. |
| V51-07 | `implementado` | `c5eadf9` | `auth_epoch` en OAuth + `merge_preferences_preserving_live_auth` + `private_listening` en integraciones | Revisión E2E en UI con cuentas reales. |
| V51-08 | `validado` | `cf2b8a3` | Companion 64 KiB, `MAX_COMMAND_LEN`, rate limit, `MAX_WS_CONNECTIONS = 16` | Ninguno en lógica. |
| V51-09 | `validado` | `d637534` | `downloads_index.json.bak` recuperable + `InFlightDownloadGuard` + `250 MiB` cap | Ninguno en lógica. |
| V51-10 | `validado` | `d9d9bd3` | `RangeProxy` cap 8 conns, ruta `/video`, 32 headers, `join` en `Drop` | 100 ciclos de video con FFmpeg real. |
| V51-11 | `implementado` | `369286d` | `SECURITY.md`, `deny.toml`, `.github/workflows/security.yml` | Ejecución efectiva de `cargo audit` / `cargo deny` en CI o máquina con herramientas instaladas; SBOM/Authenticode. |
| V51-12 | `implementado` | `1719da9` | DSP NaN/Inf sanitization, aislamiento estéreo, ganancia ±1 dB, playlist 10.000 entradas + 100 ciclos | Perfilado ETW/WPR en Windows físico. |
| V51-13 | `pendiente` | — | Gates locales automatizados en verde | Soak físico 24h/72h, comparación con Aeri y aprobación del propietario. |

## 2. Fase v5.2.0 (`V52-00` .. `V52-18`) — Artefactos automatizados completados

- **V52-00** (`2315c61`): [invariants.md](invariants.md) (flujo, propiedad, presupuestos globales y matriz Riesgo→Código→Prueba→Gate).
- **V52-01** (`2315c61`): Tests generativos de 1.000 secuencias con semilla fija en `ytmd-core/src/store.rs` y `ytmd-audio/src/lib.rs`.
- **V52-02 / V52-03 / V52-04** (`f34af47`): [unsafe-ffi-audit.md](unsafe-ffi-audit.md), estrés de 100k muestras en `ring_buffer.rs` y corpus adversario en `parser.rs`, `stream_source.rs` y `config.rs` (Miri/libFuzzer en runner nightly/Linux quedan como `pendiente` en CI).
- **V52-08** (`1719da9`): Sanitización NaN/Inf, aislamiento L/R y ganancia EQ verificada en `dsp.rs`.
- **V52-10 / V52-13 / V52-15 / V52-16** (`233e6f2`): Pruebas de secretos canario, chaos test de 100 ciclos en `ytmd-audio`, [threat-model.md](threat-model.md) y [adr.md](adr.md).
- **V52-18 / G52**: Pendiente de soak físico de 72 h y ejecución de `cargo-audit`/`cargo-deny` en CI.

## 3. Fase v5.3.0 (`V53-00` .. `V53-12`) — Preparación de harness y pendientes físicos

- **V53-02**: Creado arnés de muestreo reproducible [tools/run-soak-and-bench.ps1](../../tools/run-soak-and-bench.ps1) (CSV/JSON con p50/p95/max de `PrivateMemorySize64`, `WorkingSet64`, handles, hilos y CPU).
- **V53-00, V53-01, V53-03..V53-12**: `pendiente / N/D` — requieren laboratorio físico Windows, ejecución de soak 168 h, comparación A/B frente a snapshot congelado de Aeri, beta controlada y autorización explícita del propietario (`G53-R` / `G53-S`).
