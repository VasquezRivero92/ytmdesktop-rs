# Threat Model (STRIDE) — ytmdesktop-rs

**Base:** `v5.1.0-work`

## 1. Activos y límites de confianza

| Activo | Almacenamiento / Transporte | Límite de confianza |
|---|---|---|
| Cookies / OAuth YouTube Music | Windows Credential Manager (`vault.rs`), memoria | Proceso local vs red HTTPS externa. |
| Tokens Scrobble / Companion | Windows Credential Manager (`vault.rs`) | Proceso local vs clientes LAN (opt-in). |
| Flujos de audio/video | HTTPS (`rustls`), proxy loopback `127.0.0.1` | Upstream YouTube vs `RangeProxy` / `ffmpeg`. |
| Actualizador | HTTPS + Ed25519 + SHA-256 (`updates.rs`) | GitHub Releases vs verificador criptográfico local. |

## 2. Mitigaciones por superficie

| Superficie | Amenaza STRIDE | Mitigación implementada |
|---|---|---|
| Companion API v1 (`api_v1.rs`) | Spoofing / Tampering / DoS | Localhost por defecto (`127.0.0.1`), CORS deshabilitado por defecto, emparejamiento con confirmación UI, `DefaultBodyLimit` 64 KiB, `MAX_COMMAND_LEN = 64`, `MAX_ID_LEN = 128`, `MAX_WS_CONNECTIONS = 16`, `MAX_TEMP_CODES = 64`, `REQUEST_CODE_COOLDOWN = 2s`, HTTP 413/429/503. |
| Proxy local de video (`video_player.rs`) | SSRF / DoS / Information Disclosure | Bind exclusivo `127.0.0.1:0`, destino fijado al abrir (`HttpRangeFetcher`), `MAX_PROXY_CONNECTIONS = 8`, validación `/video` + `GET`/`HEAD` + `MAX_PROXY_HEADERS = 32`, sin exposición de URL upstream en respuestas HTTP. |
| Bóveda y configuración (`vault.rs`, `config.rs`, `config_saver.rs`) | Information Disclosure / Tampering | `#[serde(skip_serializing)]` en todos los secretos, persistencia en Credential Manager, escritor único serializado `ConfigSaver`, redacción de URLs/tokens en errores (`redact_sensitive`, `redact_url`). |
| Actualizador (`updates.rs`) | Tampering / Elevation / Downgrade | Verificación Ed25519 obligatoria del manifiesto, rechazo de URLs no-HTTPS, validación SHA-256 antes de ejecutar, política anti-downgrade. |
| Descargas (`downloads.rs`) | Path Traversal / DoS / Corrupción | `sanitize_filename`, límite `MAX_DOWNLOAD_BYTES = 250 MiB`, escritura temporal `.part` + `sync_all` + `downloads_index.json.bak` recuperable. |
| Apertura externa (`integrations/lib.rs`) | Command Injection | `validate_http_url` restringe esquemas `http`/`https` y rechaza caracteres de control/shell antes de `ShellExecuteW`. |
