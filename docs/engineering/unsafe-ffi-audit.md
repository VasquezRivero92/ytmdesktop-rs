# Auditoría de `unsafe` y FFI — ytmdesktop-rs

**Base:** `v5.1.0-work` (`2315c61`)

## Resumen por crate

| Crate | Bloques `unsafe` propios | Propósito |
|---|---|---|
| `ytmd-core` | `0` | 100% Rust seguro. |
| `ytmd-audio` | `0` | 100% Rust seguro (atomics `Acquire`/`Release`/`SeqCst`, `crossbeam-channel`, Rodio/Symphonia). |
| `ytmd-innertube` | `0` | 100% Rust seguro. |
| `ytmd-integrations` | Win32 FFI (`taskbar.rs`, `vault.rs`, `autostart.rs`, `awake.rs`, `lib.rs`) | Thumbbar `ITaskbarList3`, `HICON`/`HBITMAP`, subclassing HWND, Credential Manager (`CredReadW`/`CredWriteW`/`CredDeleteW`/`CredFree`), `ShellExecuteW`, `SetThreadExecutionState`, `CreateMutexW`. |
| `ytmd-app` | Win32 FFI (`ui/listening.rs`, `ui/performance.rs`) | `DwmSetWindowAttribute` (backdrop), `GetProcessMemoryInfo` (métricas de proceso). |

## Invariantes verificados

1. **`ytmd-integrations/src/vault.rs`:**
   - Todos los punteros devueltos por `CredReadW` se liberan con `CredFree` en el mismo ámbito antes de retornar.
   - `CredentialBlob` se copia validando longitud y codificación UTF-8 (`String::from_utf8_lossy` / slice acotado a `CredentialBlobSize`).
2. **`ytmd-integrations/src/taskbar.rs`:**
   - `CreateDIBSection` / `CreateBitmap` / `CreateIconIndirect`: los `HBITMAP` temporales se liberan con `DeleteObject` y los `HICON` se destruyen con `DestroyIcon` en `Drop for TaskbarControls`.
   - `SetWindowSubclass` / `RemoveWindowSubclass`: el puntero `Box<SubclassState>` se recupera y libera en `WM_NCDESTROY` / teardown, evitando fugas o UAF tras cierre de ventana.
   - `slice::from_raw_parts_mut(bits, pixel_count * 4)`: solo se invoca tras comprobar `!bits.is_null()` y sobre el tamaño exacto `width * height * 4` asignado por `CreateDIBSection`.
3. **`ytmd-integrations/src/lib.rs` (`open_external_url`):**
   - Valida esquema `http`/`https` y ausencia de caracteres de control/shell antes de `ShellExecuteW` (nunca invoca `cmd /c`).
4. **`ytmd-app/src/ui/performance.rs`:**
   - `PROCESS_MEMORY_COUNTERS` inicializado con `std::mem::zeroed()` y `cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32` antes de `GetProcessMemoryInfo`.

## Limitaciones declaradas

- Miri no ejecuta FFI real de Windows (`windows` crate / WASAPI / DWM); la verificación de los módulos puros en Rust (`ring_buffer`, `parser`, `store`, `stream_source`) es compatible con Miri, mientras que FFI de Windows se valida en pruebas de integración y compilación nativa en Windows.
