# YouTube Music Desktop App (`ytmdesktop-rs`)

Aplicación de escritorio **100% nativa en Rust** para YouTube Music — **sin Electron, sin Chromium y sin WebView**.

## Versión 4.0.0 para Windows

- En **Configuración → Personalizar reproductor** activa la mezcla automática y elige 4, 8 o 16 pulsos. Con una estimación de 120 BPM equivalen a 2, 4 y 8 segundos. La aplicación estima el tempo de la pista que termina y muestra el fundido previsto. No modifica la velocidad ni sincroniza la fase de las dos pistas. Si el análisis resulta insuficiente usa el fundido manual.
- El **mando móvil** muestra el tiempo transcurrido, la duración, el volumen y la cola en páginas de 12 canciones. Pulsa una fila para reproducirla. Puedes alternar el silencio, el orden aleatorio y la repetición de una canción o de toda la cola. Los pasos de vinculación aparecen más abajo.
- **Configuración → Acerca de** indica si hay un canal de actualizaciones firmadas. Las compilaciones con canal permiten volver a consultar la versión y verificar su firma. La distribución local sin canal requiere instalar las nuevas versiones manualmente.

## Versión 3.4.0 para Windows

En **Historial → Mi resumen** selecciona 7, 30 o 90 días para comparar los minutos escuchados con el período anterior de igual duración. Cada intervalo incluye el día de hoy y cada escucha se asigna al día local en que empezó. **Todo** muestra los totales históricos y el gráfico de los últimos 30 días. Pulsa **Actualizar** para consultar las escuchas más recientes.

- Las estadísticas cuentan las reproducciones con tiempo registrado en SQLite. Las canciones distintas se agrupan por identificador. El historial sincronizado y la lista antigua de recientes no aportan minutos.
- Pasa el puntero por una barra para ver la fecha y los minutos. Pulsa una canción para escucharla o **Reproducir mi top** para sustituir la cola por las diez canciones más escuchadas disponibles, ordenadas por número de reproducciones.
- **Exportar JSON** guarda el resumen, el gráfico, las clasificaciones y hasta 100 canciones recientes según el filtro en la subcarpeta local `resumenes`. La aplicación muestra la ruta al terminar. Los archivos contienen títulos, artistas e identificadores y se conservan al borrar el historial.
- En **Historial** puedes elegir la fuente, pausar el registro local y borrar las escuchas de este equipo con confirmación. La cola y el historial de YouTube Music se conservan.
- En **Configuración → Personalizar reproductor** elige si Inicio muestra canciones recientes, favoritos locales o ningún acceso rápido.

Para regenerar las catorce vistas de prueba con datos ficticios, establece `$env:YTMD_UI_PREVIEW="1"` en PowerShell y ejecuta `cargo test --release --locked -p ytmd-app offline_layouts`. Los PNG quedan en `dist/preview-4.0`.

## Versión 3.3.0 para Windows

- Inicio muestra una selección destacada, accesos al historial reciente y portadas alternativas cuando faltan imágenes. «Reproducir todo» crea una cola con las canciones disponibles en el orden de la sección.
- En la vista de reproducción puedes alternar entre la letra y las siguientes canciones. Pulsa F10 para entrar o salir del modo inmersivo.
- La barra lateral, los controles y la configuración se adaptan al ancho de la ventana. En Apariencia puedes previsualizar los temas y ajustar la escala. En la personalización del reproductor puedes reducir el movimiento u ocultar la selección destacada.

## Versión 3.2.0 para Windows

Abre **Configuración → Rendimiento** o utiliza **Ctrl+Shift+P**. En Windows el panel muestra CPU, memoria residente actual y máxima, actividad de la interfaz, número de canciones en cola y uso de texturas. El contador de interfaz mide actualizaciones por segundo. En pantallas estáticas baja para ahorrar recursos.

- La interfaz dibuja las filas visibles de la cola y las listas de canciones. Al filtrar se mantienen los índices originales. Las actualizaciones de progreso comparten la cola hasta que se modifica.
- La caché de texturas de portadas admite hasta 24 MiB y 128 entradas. La vista de reproducción usa imágenes de hasta 512 px y las miniaturas de lista hasta 192 px. El límite corresponde a los píxeles de las texturas retenidas, no a la memoria total del programa.
- Al minimizar se liberan texturas y se detiene el vídeo. El audio sigue activo. Cuando el visualizador está oculto, se mantiene la medición de picos para la onda y el tempo.
- La precarga abre la conexión en segundo plano. La información de la pista siguiente se reutiliza una vez durante un máximo de tres minutos. El controlador recibe avisos de apertura y comandos sin esperar al siguiente ciclo de sondeo.

### Verificación de rendimiento

Ejecuta `cargo test -p ytmd-app --release --locked queue_ui_offline -- --nocapture` para medir el coste de clonar la cola y el estado compartido, y el tiempo de CPU de egui con 1.000 pistas sintéticas. La prueba descarta cinco iteraciones iniciales y mide 100 fotogramas sin GPU, portadas, red ni reproducción de audio. Para medir la aplicación completa utiliza el panel o el script de PowerShell descrito más abajo.

El script de compilación conserva los archivos de versiones anteriores. En `dist` genera un instalador y un ejecutable con el número de versión y un archivo de sumas SHA-256.

## Funciones incorporadas en 3.1.0

- En **Configuración → Personalizar reproductor** se activan la mezcla por tempo, la expansión del minirreproductor al pasar el puntero, los colores de portada, el fondo animado, la fuente y la transparencia. Mica y Acrílico dependen de la compatibilidad de Windows 11.
- **F10** abre la vista inmersiva. **Esc** vuelve a la vista anterior. **Ctrl+K** filtra comandos, historial y favoritos locales. Al pulsar una canción se reproduce. La búsqueda en línea se solicita desde la opción de búsqueda.
- **Historial → Mi resumen** muestra minutos, reproducciones, artistas y canciones desde que se instaló esta versión. Las estadísticas se calculan localmente con SQLite. El historial anterior de hasta 200 canciones se mantiene en JSON. Borrar el historial local también elimina las reproducciones de SQLite.
- **Ecualizador** recuerda los ajustes al cambiar de dispositivo de salida. El temporizador atenúa el audio durante los últimos 30 segundos.
- La forma de onda se construye con los picos del audio que se va reproduciendo. Puedes arrastrar la barra incluso sobre zonas aún sin analizar.
- La mezcla automática estima el tempo de la pista actual y adelanta la transición según los pulsos elegidos, con un límite de 12 segundos. Si no hay una estimación suficiente se conserva el fundido configurado. La precisión depende del ritmo y del tiempo de carga de la pista siguiente.

### Datos y preferencias

La opción de continuar la sesión restaura la cola cuando la pista guardada coincide con la selección. El archivo local `listening.sqlite3` contiene estadísticas y la cola. El directorio `covers` conserva portadas en disco con limpieza periódica alrededor de 96 MiB. Pausar el historial impide registrar nuevas escuchas locales y guardar nuevas colas. La última pista, el progreso, la caché y las integraciones externas tienen controles independientes.

En Windows, las cookies y los secretos de YouTube, Last.fm, ListenBrainz y Companion se guardan en el Administrador de credenciales. Si ya existían en la configuración, la migración se realiza al iniciar la aplicación. La API WebSocket de Companion ahora requiere la cabecera `Authorization: Bearer <token>`.

### Mando web móvil

1. En el PC, activa Companion, el acceso LAN y la autorización de clientes. El acceso LAN viene desactivado.
2. Conecta el teléfono a la misma red de confianza y abre `http://IP_DEL_PC:9863/` en su navegador. Si cambiaste el puerto, usa el nuevo valor.
3. Pulsa **Vincular dispositivo**, compara el código con el del PC y acepta en el escritorio.
4. Para retirar el acceso, usa **Revocar** en la lista de clientes del PC. Desconectar en el teléfono solo quita la sesión de esa pestaña.

El mando utiliza HTTP sin cifrar. Evita redes públicas y no expongas el puerto a Internet.

### Distribución y actualizaciones

Ejecuta `./installer/build-installer.ps1` desde PowerShell para empaquetar el ejecutable de Windows. El instalador solicita confirmación antes de instalar.

El canal de actualización está desactivado en las compilaciones que no definen las dos variables siguientes al compilar. Usa un canal propio para esta variante.

- `YTMD_RELEASE_MANIFEST` debe contener la URL HTTPS directa del manifiesto.
- `YTMD_ED25519_PUBLIC_KEY` debe contener los 32 bytes de la clave pública Ed25519 en hexadecimal.

El manifiesto JSON contiene cuatro cadenas llamadas `version`, `url`, `sha256` y `signature`. La versión usa tres enteros separados por puntos. La firma Ed25519 en hexadecimal cubre los bytes UTF-8 de la versión, la URL HTTPS del instalador y su SHA-256 hexadecimal, separados por saltos LF sin salto final. Conserva la clave privada fuera del repositorio. Las URL deben responder sin redirecciones. Al iniciar, la aplicación comprueba el manifiesto, descarga una versión superior y verifica el archivo antes de ofrecer abrirlo. El instalador requiere confirmación.

Para generar el manifiesto desde la raíz tras compilar el instalador con el canal configurado, el responsable de publicación puede ejecutar el siguiente comando con su propia clave Ed25519 PKCS#8 en DER y la URL final del instalador.

```powershell
cargo run --release --locked -p ytmd-app --example sign_release -- "X:\claves\publicacion.der" "https://example.invalid/YoutubeMusicDesktop-Setup-4.0.0.exe"
```

El ejemplo usa rutas ilustrativas. La herramienta comprueba que la clave corresponde a la pública configurada y escribe `dist/release-4.0.0.json` sin sobrescribir un manifiesto existente. La publicación es independiente. Esta firma corresponde al manifiesto y no sustituye Authenticode.

### Pruebas y rendimiento

Ejecuta `cargo test --workspace --locked` y `node tests/remote.mjs`. La prueba móvil simula las respuestas de Companion. Con el reproductor abierto, `./tools/medir-rendimiento.ps1 -Segundos 30` mide CPU y memoria residente del proceso. Repite la medición en reposo, reproduciendo y minimizado para comparar estados.

## Arquitectura del Workspace

- [`crates/ytmd-core`](crates/ytmd-core) — Modelos de dominio (`PlayerState`, `PlayerQueue`, `VideoDetails`), configuración persistente (`AppConfig` en JSON), comandos/eventos y `PlayerStateStore`.
- [`crates/ytmd-innertube`](crates/ytmd-innertube) — Cliente nativo de la API InnerTube de YouTube Music (búsqueda, inicio, explorar, biblioteca, álbumes/playlists, cola, letras, likes y resolución directa de streams de audio con fallback opcional a `yt-dlp`).
- [`crates/ytmd-audio`](crates/ytmd-audio) — Motor de reproducción de audio nativo en Rust basado en `rodio` + `symphonia` con streaming por rangos HTTP (`HttpRangeFetcher` / `PagedStreamReader`) y soporte de `seek`.
- [`crates/ytmd-integrations`](crates/ytmd-integrations) — Integraciones nativas del sistema y de terceros:
  - **Companion Server** (`axum` + WebSocket + mDNS en el puerto `9863`, compatible con API v1 de `ytmdesktop`)
  - **Controles Multimedia del SO** (`souvlaki`: Windows SMTC / macOS / Linux MPRIS)
  - **Discord Rich Presence** (`discord-rich-presence`)
  - **Last.fm Scrobbling** (autenticación y scrobble nativo)
  - **Bandeja del sistema** (`tray-icon`), **Atajos globales** (`global-hotkey`) y **Notificaciones nativas** (`notify-rust`)
- [`crates/ytmd-app`](crates/ytmd-app) — Interfaz gráfica nativa acelerada por GPU con `egui` / `eframe` (tema oscuro YouTube Music, barra de reproducción, cola interactiva, letras, miniplayer flotante, modal de autorización Companion y configuración completa).

## Requisitos

- Rust toolchain (`rustc` / `cargo`)
- *(Opcional)* `yt-dlp` en el `PATH` como respaldo si YouTube cambia la resolución directa de algún stream.

## Compilar y ejecutar

```bash
# Ejecutar en modo desarrollo
cargo run -p ytmd-app

# Compilar binario optimizado
cargo build --release

# Ejecutar suite de tests
cargo test --workspace
```

## Licencia

[GPL-3.0-only](LICENSE)
