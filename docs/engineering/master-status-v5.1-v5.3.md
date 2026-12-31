# Estado maestro de ingeniería — ytmdesktop-rs v5.1.0 → v5.3.0

**Rama:** `v5.1.0-work` (derivada de `v5.0.0` `adf8eecfe2f9e68dca2e0abcc46095ffc80cc976`)  
**Política:** Sin push a `main` ni publicación de release sin aprobación del propietario.  
**Nota de estado:** `implementado` indica que el código y las pruebas unitarias/aisladas locales pasan; la certificación final de gates (`G51`, `G52`, `G53-R`, `G53-S`) requiere además ejecución de CI en GitHub Actions y pruebas físicas en Windows (soak, hotplug, loopback WASAPI, FFmpeg y comparativa física contra Aeri).

## 1. Fase v5.1.0 (`V51-00` .. `V51-13`)

| ID | Estado | SHA | Evidencia / Artefacto | Pendiente / N/D físico o CI |
|---|---|---|---|---|
| V51-00 | `implementado` | `70da2e1` | [docs/v5.1.0-baseline.md](../../docs/v5.1.0-baseline.md) | Mediciones físicas de runtime en V53. |
| V51-01 | `implementado` | `4088e19` | `SessionCoordinator` en `ytmd-audio/src/lib.rs` | Crossfade acústico físico de 10s en Windows. |
| V51-02 | `implementado` | `08aacd7` | Ventana deslizante + `PagedStreamReader` (tests 20 MiB) | Stream real en vivo / 100 MiB físico. |
| V51-03 | `implementado` | `9912c6f` | `PlayerCommandSender`/`Receiver` + `AudioEngine` prioritario + HTTP 429/503 | p95 UI/aceptación en hardware físico. |
| V51-04 | `implementado` | `6855454`, `23dab1e` | `GaplessSlot` + `GaplessChainSource` + `try_promote_gapless_next` atómico con `generation` y `queue_rev` (H03) | Loopback WASAPI físico en Windows. |
| V51-05 | `implementado` | `0cb37a6` | Sondeo `Sink::try_new` + fingerprint + `StreamRecoveryBudget` + `shutdown()` | 50 ciclos físicos USB/BT/HDMI en Windows. |
| V51-06 | `implementado` | `c182a18`, `b9e662c` | `ConfigSaver` escritor único, `ConfigPersistence` en `companion`, slot `latest-wins` sin descarte por saturación (H01) | Pruebas IO/soak reales en Windows. |
| V51-07 | `implementado` | `c5eadf9`, `b9e662c` | `auth_epoch` validado dentro de `ConfigSaver`, cancelación de login en vuelo en `controller.rs` y `private_listening` (H02) | Revisión E2E en UI con cuentas reales. |
| V51-08 | `implementado` | `cf2b8a3`, `b9e662c` | Companion 64 KiB, rate limit, `MAX_WS_CONNECTIONS = 16`, persistencia sin mantener lock (H01) | Carga local prolongada y revocación E2E. |
| V51-09 | `implementado` | `d637534` | `downloads_index.json.bak` recuperable + `InFlightDownloadGuard` + `250 MiB` cap | Crash real / disco lleno / 20 descargas concurrentes. |
| V51-10 | `implementado` | `d9d9bd3`, `a059a0d` | `RangeProxy` cap 8 conns, lectura acotada pre-asignación (`read_bounded_line`), deadline 5s y `join` de workers en `Drop` (H05) | 100 ciclos de video con FFmpeg real. |
| V51-11 | `implementado` | `369286d`, H07 | `SECURITY.md`, `deny.toml`, `.github/workflows/security.yml` con `cargo audit` en ambos lockfiles y triggers `v5.*` | Ejecución efectiva en GitHub Actions; SBOM/Authenticode. |
| V51-12 | `implementado` | `1719da9` | DSP NaN/Inf sanitization, aislamiento estéreo, ganancia ±1 dB, playlist 10k + 100 ciclos | Perfilado ETW/WPR en Windows físico. |
| V51-13 | `pendiente` | — | Gates locales automatizados en verde | Soak físico 24h/72h, CI Windows en GitHub y aprobación del propietario (`G51`). |

## 2. Remediación de auditoría `4081ce9` (`H01` .. `H07`)

- **H01 + H02** (`b9e662c`): Escritor único `ConfigSaver` con slot `latest-wins`, trait `ConfigPersistence` para `companion`, validación de `auth_epoch` dentro del escritor y cancelación de tareas de login en vuelo.
- **H03** (`23dab1e`): `AudioStatus.generation`, `queue_rev` en `PlayerStateStore`, promoción atómica `try_promote_gapless_next` y verificación de generación/revisión en `spawn_next_prefetch_and_gapless`.
- **H04** (`2125aed`): Política multiplataforma documentada en `AppConfig::to_redacted_json()` y tests canario separados (`canary_secrets_never_appear_in_redacted_config_json` multiplataforma + `#[cfg(windows)] canary_secrets_never_appear_in_windows_disk_config_json`).
- **H05** (`a059a0d`): Lectura acotada pre-asignación `read_bounded_line` + presupuesto agregado `32 KiB` + deadline `5s` + `join()` de worker threads en `RangeProxy::drop`.
- **H06**: Arnés [tools/run-soak-and-bench.ps1](../../tools/run-soak-and-bench.ps1) con fijación de PID/`StartTime`, detección de caídas/reinicios/hangs, CPU % real, CSV streaming, procesos hijos y `-SelfTest` validado.
- **H07**: Workflows [.github/workflows/ci.yml](../../.github/workflows/ci.yml) y [.github/workflows/security.yml](../../.github/workflows/security.yml) habilitados para ramas `v5.*`, job `linux-auxiliary` y `cargo audit` explícito sobre `Cargo.lock` e `installer/Cargo.lock`.

## 3. Fase v5.2.0 (`V52-00` .. `V52-18`) y v5.3.0 (`V53-00` .. `V53-12`)

- **V52-00 .. V52-16**: Documentación base ([invariants.md](invariants.md), [unsafe-ffi-audit.md](unsafe-ffi-audit.md), [threat-model.md](threat-model.md), [adr.md](adr.md)) y tests generativos/adversarios/canary/chaos implementados; faltan Loom/Miri/libFuzzer en CI nightly, circuit breaker completo en InnerTube, observabilidad/cuotas globales y perfilado ETW (`G52` pendiente).
- **V53-02**: Arnés [tools/run-soak-and-bench.ps1](../../tools/run-soak-and-bench.ps1) endurecido (`H06`) con `-SelfTest` aprobado.
- **V53-00, V53-01, V53-03..V53-12**: `pendiente / N/D` — requieren laboratorio físico Windows, soak 168 h, comparación A/B frente a snapshot congelado de Aeri (`a39cd0c`), beta controlada y autorización explícita del propietario (`G53-R` / `G53-S`).
