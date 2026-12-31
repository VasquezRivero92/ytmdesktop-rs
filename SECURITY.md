# Política de seguridad (`ytmdesktop-rs`)

## Versiones soportadas

| Serie | Estado |
|---|---|
| `v5.x` | Soportada (rama principal y desarrollo v5.1+) |
| `v4.x` | Sin soporte activo; actualizar a `v5.x` |

## Reporte de vulnerabilidades

Si encuentras una vulnerabilidad de seguridad (por ejemplo en el servidor Companion, actualización firmada, manejo de credenciales o proxy local de video), repórtala de forma privada mediante **GitHub Security Advisories** en el repositorio `VasquezRivero92/ytmdesktop-rs` antes de abrir un issue público.

Incluye versión/SHA, pasos reproducibles y alcance. No adjuntes cookies reales, tokens OAuth ni claves privadas.

## Límites de confianza y controles vigentes

- **Credenciales en reposo:** Los secretos (cookies de YouTube Music, tokens OAuth, Last.fm, ListenBrainz y tokens Companion) se almacenan en **Windows Credential Manager** y se excluyen de `config.json` (`#[serde(skip_serializing)]`).
- **Control remoto (Companion API v1):** Enlazado por defecto a `127.0.0.1` y sin CORS permisivo. La exposición LAN (`companion_server_allow_lan`) es opt-in y requiere emparejamiento explícito con confirmación del usuario en UI.
- **Actualizador integrado:** Manifiestos `release.json` verificados con firma **Ed25519**, descarga exclusivamente sobre **HTTPS**, verificación **SHA-256** del instalador y protección anti-downgrade.
- **Proxy local de video:** Enlazado exclusivamente a `127.0.0.1` con puerto efímero, límite de conexiones concurrentes y validación de rutas y cabeceras.
- **Dependencias y toolchain:** Compilación con `--locked` sobre `Cargo.lock` e `installer/Cargo.lock`, auditada mediante `.github/workflows/security.yml` (`cargo-audit` y `cargo-deny`).
