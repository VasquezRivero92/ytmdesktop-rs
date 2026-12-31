# YouTube Music Desktop App (`ytmdesktop-rs`)

[![CI](https://github.com/VasquezRivero92/ytmdesktop-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/VasquezRivero92/ytmdesktop-rs/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/VasquezRivero92/ytmdesktop-rs?label=release)](https://github.com/VasquezRivero92/ytmdesktop-rs/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-2021-orange.svg)](https://www.rust-lang.org/)

Aplicación de escritorio **100% nativa en Rust** para YouTube Music — **sin Electron, sin Chromium y sin WebView**.

---

## Descarga (Windows)

Descarga la última versión desde [GitHub Releases](https://github.com/VasquezRivero92/ytmdesktop-rs/releases/latest):

- **`YoutubeMusicDesktop-Setup-4.0.9.exe`** — Instalador nativo para Windows (solicita confirmación antes de instalar e incluye actualizaciones firmadas).
- **`SHA256-4.0.9.txt`** — Suma de verificación SHA-256.

Para verificar la integridad en PowerShell:

```powershell
Get-FileHash .\YoutubeMusicDesktop-Setup-4.0.9.exe -Algorithm SHA256
```

---

## Características principales

- **Reproducción 100% nativa:** motor de audio en Rust (`rodio` + `symphonia`) con streaming por rangos HTTP, soporte de `seek`, forma de onda en tiempo real, ecualizador con memoria por dispositivo de salida, temporizador con atenuación de 30 s y mezcla automática por tempo (4, 8 o 16 pulsos).
- **Interfaz nativa acelerada por GPU (`egui` / `eframe`):** temas personalizables (incluyendo Mica/Acrílico en Windows 11), colores adaptados a la portada, modo inmersivo (`F10`), paleta de comandos rápida (`Ctrl+K`), miniplayer flotante, letras y cola virtualizada.
- **Estadísticas e historial local (SQLite):** panel **Historial → Mi resumen** con comparativas de 7, 30, 90 días y totales históricos, botón **Reproducir mi top** y exportación a JSON.
- **Mando web móvil (Companion Server):** controla reproducción, volumen, silencio, aleatorio, repetición y cola desde el teléfono en tu red local.
- **Integraciones del sistema y terceros:** controles multimedia del SO (Windows SMTC / macOS / Linux MPRIS), Discord Rich Presence, Last.fm, ListenBrainz, bandeja del sistema, atajos globales y notificaciones nativas.
- **Seguridad y privacidad:** en Windows, cookies y secretos (YouTube, Last.fm, ListenBrainz y Companion) se almacenan en el Administrador de credenciales; la API WebSocket de Companion requiere `Authorization: Bearer <token>`.
- **Bajo consumo y telemetría local:** monitor de rendimiento integrado (`Ctrl+Shift+P` o **Configuración → Rendimiento**), caché de portadas acotada (24 MiB en texturas / ~96 MiB en disco) y liberación automática de recursos al minimizar.

---

## Novedades de la serie 4.0

### Versión 4.0.9
- **Discord Rich Presence mejorado:** corrige el bloqueo de actualizaciones al cambiar de canción (evita el *rate limit* enviando solo cambios reales de pista, estado o *seek*), muestra la portada real de la canción (con respaldo limpio a `i.ytimg.com/vi/<ID>/hqdefault.jpg` en lugar del logo), limpia el estado al pausar como Spotify y reconecta automáticamente si Discord se abre después.

### Versión 4.0.8
- **Corrección de solapamiento en barra superior:** el ancho útil de la barra superior (`bar_w`) ahora usa directamente el espacio libre a la izquierda de los botones de ventana (tanto en vista completa como en modo compacto), evitando que el botón de cuenta se superponga sobre **Minimizar / Maximizar / Cerrar**.

### Versión 4.0.7
- **Controles de ventana en la esquina superior derecha:** los botones de **Minimizar**, **Restaurar/Maximizar** y **Cerrar** se ubican en la esquina superior derecha con el margen y área de arrastre ajustados.

### Versión 4.0.6
- **Tamaño mínimo de ventana normal (`800×600`):** la ventana principal no puede redimensionarse ni restaurarse por debajo de `800×600` (incluyendo al salir del modo miniplayer), sin alterar el tamaño del modo miniplayer.

### Versión 4.0.5
- **Controles de ventana en la esquina superior izquierda:** los botones de **Cerrar**, **Restaurar/Maximizar** y **Minimizar** se ubican en la esquina superior izquierda con el área de arrastre y la barra superior (normal y compacta) correctamente desplazadas a su derecha.

### Versión 4.0.4
- **Corrección de reproducción de vídeo:** el verificador de streams de vídeo ahora valida más allá de 1.5 MB (`Range`), soporta sesión autenticada/refresco de `visitorData` y acepta formatos `1080p` y `WebM` (VP9/AV1) como respaldo. Además, `VideoPlayer` limita reconexiones y timeouts de `ffmpeg` (`10 s` red / `15 s` arranque) y muestra el error real en lugar de quedarse bloqueado en *"Cargando video..."*.

### Versión 4.0.3
- Corrección de advertencia de compatibilidad futura de Rust en la barra de título (`chrome.rs`, compilación sin advertencias) y mejora de estabilidad al subir binarios en `tools/publish-release.ps1`.

### Versión 4.0.2
- **Actualizaciones firmadas vía GitHub Releases:** el cliente de actualizaciones ahora sigue redirecciones HTTPS (necesarias para descargar desde GitHub Releases) manteniendo la verificación criptográfica Ed25519 + SHA-256.
- Nuevo script [`tools/publish-release.ps1`](tools/publish-release.ps1) para compilar con el canal activo, firmar `release.json` y publicar el release automáticamente.

### Versión 4.0.1
- Sincronización de versión de la aplicación y del instalador nativo (`4.0.1`) y publicación oficial en GitHub Releases con verificación SHA-256.

### Versión 4.0.0
- **Mezcla automática por tempo:** en **Configuración → Personalizar reproductor** activa la mezcla automática y elige 4, 8 o 16 pulsos (a 120 BPM equivalen a 2, 4 y 8 segundos). La aplicación estima el tempo de la pista que termina y muestra el fundido previsto (sin modificar velocidad ni fase; si el análisis es insuficiente usa el fundido manual).
- **Mando móvil mejorado:** muestra tiempo transcurrido, duración, volumen y cola en páginas de 12 canciones. Permite pulsar cualquier fila para reproducirla y alternar silencio, orden aleatorio y repetición (pista o cola).
- **Canal de actualizaciones firmadas:** **Configuración → Acerca de** indica si la compilación tiene un canal configurado para consultar versiones y verificar su firma Ed25519.

<details>
<summary><strong>Historial de versiones anteriores (3.4.0 – 3.1.0)</strong></summary>

### Versión 3.4.0
- **Historial → Mi resumen** con intervalos de 7, 30, 90 días y **Todo**, comparando minutos escuchados respecto al período anterior.
- Conteo basado en tiempo registrado en SQLite; botón **Reproducir mi top** (10 canciones más escuchadas) y **Exportar JSON** a la subcarpeta local `resumenes`.
- Controles en **Historial** para elegir fuente, pausar registro local y borrar escuchas locales con confirmación.
- Personalización de accesos rápidos en Inicio (recientes, favoritos locales o ninguno).

### Versión 3.3.0
- Inicio con selección destacada, accesos al historial reciente, portadas alternativas y «Reproducir todo».
- Alternancia entre letra y siguientes canciones en la vista de reproducción; `F10` para modo inmersivo.
- Diseño adaptable al ancho de ventana, previsualización de temas, escala de interfaz y opción de reducir movimiento.

### Versión 3.2.0
- Panel **Configuración → Rendimiento** (`Ctrl+Shift+P`) con CPU, memoria residente actual/máxima, actividad de interfaz, cola y texturas.
- Listas y cola virtualizadas; caché de texturas acotada a 24 MiB / 128 entradas (512 px en reproducción, 192 px en miniaturas).
- Al minimizar se liberan texturas y se detiene el vídeo manteniendo el audio activo.
- Precarga en segundo plano de la siguiente pista (reutilizada hasta 3 minutos).

### Versión 3.1.0
- Personalización del reproductor (mezcla por tempo, expansión del minirreproductor, colores de portada, fondo animado, fuente y transparencia Mica/Acrílico).
- Atajos `F10` (inmersivo), `Esc` (volver) y `Ctrl+K` (paleta de comandos, historial y favoritos).
- Primer lanzamiento de estadísticas locales en SQLite, ecualizador persistente por dispositivo, temporizador con atenuación de 30 s y forma de onda interactiva.

</details>

---

## Mando web móvil

1. En el PC, activa **Companion**, el **acceso LAN** (desactivado por defecto) y la **autorización de clientes**.
2. Conecta el teléfono a la misma red local de confianza y abre `http://IP_DEL_PC:9863/` en su navegador (o el puerto configurado).
3. Pulsa **Vincular dispositivo**, compara el código con el del PC y acepta en el escritorio.
4. Para retirar el acceso, usa **Revocar** en la lista de clientes del PC. Desconectar desde el teléfono solo cierra la sesión de esa pestaña.

> **Nota de seguridad:** el mando utiliza HTTP sin cifrar. Evita redes públicas y no expongas el puerto a Internet.

---

## Datos y preferencias locales

- `listening.sqlite3` guarda las estadísticas de escucha y la cola local (la opción de continuar sesión restaura la cola si la pista coincide).
- `covers/` conserva portadas en disco con limpieza periódica alrededor de 96 MiB.
- Pausar el historial detiene el registro local y el guardado de colas. Última pista, progreso, caché e integraciones externas tienen controles independientes.
- En Windows, cookies y secretos (YouTube, Last.fm, ListenBrainz y Companion) se almacenan en el **Administrador de credenciales** (migrados automáticamente desde configuraciones anteriores).

---

## Arquitectura del Workspace

- [`crates/ytmd-core`](crates/ytmd-core) — Modelos de dominio (`PlayerState`, `PlayerQueue`, `VideoDetails`), configuración persistente (`AppConfig` en JSON), i18n, comandos/eventos y `PlayerStateStore`.
- [`crates/ytmd-innertube`](crates/ytmd-innertube) — Cliente nativo de la API InnerTube de YouTube Music (búsqueda, inicio, explorar, biblioteca, álbumes/playlists, cola, letras, likes, SponsorBlock y resolución directa de streams con respaldo opcional en `yt-dlp`).
- [`crates/ytmd-audio`](crates/ytmd-audio) — Motor de reproducción de audio nativo en Rust basado en `rodio` + `symphonia` con streaming por rangos HTTP (`HttpRangeFetcher` / `PagedStreamReader`), DSP/ecualizador y `seek`.
- [`crates/ytmd-integrations`](crates/ytmd-integrations) — Integraciones nativas del sistema y terceros:
  - **Companion Server** (`axum` + WebSocket + mDNS en el puerto `9863`, compatible con API v1 de `ytmdesktop`)
  - **Controles Multimedia del SO** (`souvlaki`: Windows SMTC / macOS / Linux MPRIS)
  - **Discord Rich Presence**, **Last.fm** y **ListenBrainz**
  - **Bandeja del sistema** (`tray-icon`), **Atajos globales** (`global-hotkey`), **Notificaciones nativas** (`notify-rust`) y bóveda de credenciales (`vault`).
- [`crates/ytmd-app`](crates/ytmd-app) — Interfaz gráfica nativa acelerada por GPU con `egui` / `eframe`, historial SQLite, monitor de rendimiento, actualizaciones firmadas y previsualizaciones offline.
- [`installer`](installer) — Instalador nativo para Windows y script de empaquetado (`installer/build-installer.ps1`).

---

## Requisitos

- Toolchain de Rust (`rustc` / `cargo`)
- *(Opcional)* `yt-dlp` en el `PATH` como respaldo si YouTube cambia la resolución directa de algún stream.
- *(Opcional, para pruebas del mando móvil)* Node.js.

---

## Compilar, empaquetar y probar

```powershell
# Ejecutar en modo desarrollo
cargo run -p ytmd-app

# Compilar binario optimizado
cargo build --release --locked -p ytmd-app

# Generar instalador, ejecutable portable y SHA-256 en dist/
./installer/build-installer.ps1

# Ejecutar suite de pruebas completa
cargo test --workspace --locked
node tests/remote.mjs
```

### Pruebas de rendimiento y vistas previas

- **Benchmark UI offline (1.000 pistas sintéticas):**
  ```powershell
  cargo test -p ytmd-app --release --locked queue_ui_offline -- --nocapture
  ```
- **Medición de CPU/memoria en vivo (con la app abierta):**
  ```powershell
  ./tools/medir-rendimiento.ps1 -Segundos 30
  ```
- **Regenerar vistas de prueba UI (PNG en `dist/preview-4.0`):**
  ```powershell
  $env:YTMD_UI_PREVIEW = "1"
  cargo test --release --locked -p ytmd-app offline_layouts
  ```

### Canal de actualizaciones firmadas (Ed25519)

El canal de actualización queda desactivado salvo que se definan al compilar:

- `YTMD_RELEASE_MANIFEST`: URL HTTPS del manifiesto JSON (`version`, `url`, `sha256`, `signature`). En este repositorio: `https://github.com/VasquezRivero92/ytmdesktop-rs/releases/latest/download/release.json`.
- `YTMD_ED25519_PUBLIC_KEY`: clave pública Ed25519 de 32 bytes en hexadecimal.

Para publicar una nueva versión ya firmada (manteniendo siempre la clave privada fuera del repositorio, en `%USERPROFILE%\.ytmd-release-keys\`):

1. Actualiza la versión en `Cargo.toml` e `installer/Cargo.toml` y haz push a `main`.
2. Ejecuta:
   ```powershell
   ./tools/publish-release.ps1
   ```

El script compila la aplicación y el instalador con el canal activo, firma `dist/release.json` y publica el nuevo GitHub Release. Las instalaciones existentes (`v4.0.2` en adelante) detectarán la nueva versión al iniciar o desde **Configuración → Acerca de → Buscar actualizaciones**, verificarán la firma y el SHA-256, y ofrecerán abrir el instalador.

---

## Licencia

[GPL-3.0-only](LICENSE)
