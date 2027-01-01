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
| V51-11 | `implementado` | `369286d`, H07 | `SECURITY.md`, `deny.toml`, `.github/workflows/security.yml` con `cargo audit` en ambos lockfiles y triggers `v5.*` | Repetir GitHub Actions con el nuevo SHA y verificar la firma Authenticode. |
| V51-12 | `implementado` | `1719da9` | DSP NaN/Inf sanitization, aislamiento estéreo, ganancia ±1 dB, playlist 10k + 100 ciclos | Perfilado ETW/WPR en Windows físico. |
| V51-13 | `pendiente` | — | Gates locales automatizados en verde | Soak físico 24h/72h, CI Windows en GitHub y aprobación del propietario (`G51`). |

## 2. Remediación de auditoría `4081ce9` (`H01` .. `H07`)

- **H01 + H02** (`b9e662c`): Escritor único `ConfigSaver` con slot `latest-wins`, trait `ConfigPersistence` para `companion`, validación de `auth_epoch` dentro del escritor y cancelación de tareas de login en vuelo.
- **H03** (`23dab1e`): `AudioStatus.generation`, `queue_rev` en `PlayerStateStore`, promoción atómica `try_promote_gapless_next` y verificación de generación/revisión en `spawn_next_prefetch_and_gapless`.
- **H04** (`2125aed`): Política multiplataforma documentada en `AppConfig::to_redacted_json()` y tests canario separados (`canary_secrets_never_appear_in_redacted_config_json` multiplataforma + `#[cfg(windows)] canary_secrets_never_appear_in_windows_disk_config_json`).
- **H05** (`a059a0d`): Lectura acotada pre-asignación `read_bounded_line` + presupuesto agregado `32 KiB` + deadline `5s` + `join()` de worker threads en `RangeProxy::drop`.
- **H06**: Arnés [tools/run-soak-and-bench.ps1](../../tools/run-soak-and-bench.ps1) con fijación de PID/`StartTime`, detección de caídas/reinicios/hangs, CPU % real, CSV streaming, procesos hijos y `-SelfTest` validado.
- **H07**: Workflows [.github/workflows/ci.yml](../../.github/workflows/ci.yml) y [.github/workflows/security.yml](../../.github/workflows/security.yml) habilitados para ramas `v5.*`, job `linux-auxiliary` y `cargo audit` explícito sobre `Cargo.lock` e `installer/Cargo.lock`.

## 3. Seguimiento local del 31/12/2026

Se probaron cambios locales sobre `a8bd0b8f0b8a8a73e5efef42b76888acce521757`. El SHA identifica la base. El manifiesto mantiene la versión 5.0.0. La validación remota del candidato requiere un nuevo SHA.

| Hallazgo | Evidencia local | Verificación pendiente |
|---|---|---|
| H08 | Guardados inmediato y diferido sin flush, con espera de 0 y 20 ms. Se ejercitan cola llena, cambio de época, emparejamiento y 1.000 cambios. | Cierre y bóveda de Windows con sesiones reales, caída durante escritura. |
| H09 | Campos decimales completos, límites de minutos y segundos internos, suma y multiplicación comprobadas. Pruebas en el límite de u64. | Ampliar el corpus de respuestas. |
| H10 | [La ejecución original](https://github.com/VasquezRivero92/ytmdesktop-rs/actions/runs/52989892914) informó de 11 vulnerabilidades. Tras actualizar SQLite, serde_json, zbus y egui/AccessKit, pasan localmente audit y deny en aplicación, instalador y modelos PCM. | Revisar advertencias de crates retirados, sin mantenimiento y de glib. Confirmar resultados en CI. |
| H11 | El token pasa de la solicitud al decodificador, al búfer y al estado. Pruebas de repetición, duplicados, reordenación, limpieza y búsqueda. | Captura WASAPI, cambios de dispositivo y reproducción física con transiciones concurrentes. |

Las excepciones de licencias del 31/12/2026 se aplican exclusivamente a los datos de las tipografías de `epaint_default_fonts 0.32.3` y los certificados de `webpki-roots 1.0.12`. Los textos de distribución están en [THIRD-PARTY-NOTICES.txt](../../THIRD-PARTY-NOTICES.txt) y en Ajustes → Acerca de. Cada actualización de versión obliga a revisarlas. La lista de avisos RustSec ignorados sigue vacía.

### Audio sin dispositivos físicos

En la ejecución local optimizada de `silent_callback`, 4.000 bloques de 10 ms pasaron por el procesamiento PCM y DSP en memoria. Se observaron 0 asignaciones, 0 muestras de relleno y 0 bloques por encima de 10 ms. Los tiempos de procesamiento fueron 44,8 µs en la mediana, 58,9 µs en el percentil 95, 118,5 µs en el percentil 99 y 210,3 µs de máximo. Estas cifras describen una ejecución local con datos sintéticos. La latencia del dispositivo y la continuidad de la salida WASAPI siguen pendientes.

También se verificaron búsquedas hacia adelante y atrás mediante Symphonia con un WAV creado en memoria, reordenación de duplicados durante la transición, conservación de canales al omitir silencio y recuperación ante un búfer vacío. El contador de asignaciones se usa solo como dependencia de pruebas.

### Reproducción de pruebas

En Windows se ejecutaron 162 pruebas activas del workspace. Tres están excluidas de la ejecución normal. La prueba local con FFmpeg pasó por separado con 100 ciclos sobre vídeo generado sin audio. Las dos pruebas que requieren contenido remoto quedaron sin ejecutar. La lectura de 100 MiB verificó cada byte y el desplazamiento de la ventana de 12 MiB. El proxy se cerró antes de 1 s con el origen detenido tanto en cabeceras como en el cuerpo. El autocontrol de Windows verificó el cálculo de CPU del 6,25 % y la salida prematura del proceso.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test --locked --release -p ytmd-audio --test silent_callback -- --nocapture
cargo test --locked -p ytmd-app ffmpeg_100_offline -- --ignored
cargo test --locked --manifest-path tests/pcm-model/Cargo.toml --features model
cargo +nightly miri test --locked --manifest-path tests/pcm-model/Cargo.toml
node tests/remote.mjs
./tools/run-soak-and-bench.ps1 -SelfTest
cargo build --release --locked -p ytmd-app
cargo build --release --locked --manifest-path installer/Cargo.toml
python tools/build-sbom.py
```

El generador de inventarios requiere Python 3.11 o posterior. Extrae las dependencias de compilación y ejecución para Windows x64 de los dos grafos de Cargo, comprueba los archivos de bloqueo, calcula los hashes de los binarios y verifica que el instalador incluye esa aplicación. Los dos archivos CycloneDX quedan en `dist/sbom`. El inventario de Cargo excluye programas externos como FFmpeg y bibliotecas del sistema.

## 4. Fase v5.2.0 (`V52-00` .. `V52-18`) y v5.3.0 (`V53-00` .. `V53-12`)

- **V52-00 .. V52-16**: Documentación base ([invariants.md](invariants.md), [unsafe-ffi-audit.md](unsafe-ffi-audit.md), [threat-model.md](threat-model.md), [adr.md](adr.md)) y tests generativos/adversarios/canary/chaos implementados; Loom y Miri pasan localmente en tres modelos PCM y se añadieron a CI. InnerTube limita el cuerpo mientras lo recibe y pausa temporalmente endpoints con fallos. Quedan la ejecución remota, libFuzzer, observabilidad, cuotas globales y perfilado ETW (`G52` pendiente).
- **V53-02**: Arnés [tools/run-soak-and-bench.ps1](../../tools/run-soak-and-bench.ps1) endurecido (`H06`) con `-SelfTest` aprobado.
- **V53-00, V53-01, V53-03..V53-12**: `pendiente / N/D` — requieren laboratorio físico Windows, soak 168 h, comparación A/B frente a una revisión de Aeri que se deberá congelar al certificar el candidato (referencia del informe `01490328751974bf1461e17f4bad2fb54cb469a8`), beta controlada y autorización explícita del propietario (`G53-R` / `G53-S`).
