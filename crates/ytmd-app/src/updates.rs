use anyhow::{ensure, Result};
use ring::{digest, signature};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::Duration;
#[derive(serde::Deserialize)]
struct Release {
    version: String,
    url: String,
    sha256: String,
    signature: String,
}
struct Ready {
    version: String,
    file: tempfile::TempPath,
    hash: Vec<u8>,
}
static READY: Mutex<Option<Ready>> = Mutex::new(None);
static INSTALL: AtomicBool = AtomicBool::new(false);
fn version(s: &str) -> Result<[u32; 3]> {
    let parts = s
        .split('.')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()?;
    parts
        .try_into()
        .map_err(|_| anyhow::anyhow!("Versión inválida"))
}
fn hex(s: &str, n: usize) -> Result<Vec<u8>> {
    ensure!(s.is_ascii() && s.len() == n * 2);
    Ok((0..n)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16))
        .collect::<Result<Vec<_>, _>>()?)
}
impl Release {
    fn verify(&self, key: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            self.url.starts_with("https://"),
            "La URL de actualización debe usar HTTPS"
        );
        let message = format!("{}\n{}\n{}", self.version, self.url, self.sha256);
        signature::UnparsedPublicKey::new(&signature::ED25519, key)
            .verify(message.as_bytes(), &hex(&self.signature, 64)?)
            .map_err(|_| anyhow::anyhow!("Firma de actualización inválida"))?;
        hex(&self.sha256, 32)
    }
}
async fn get(client: &reqwest::Client, url: &str, limit: usize) -> Result<Vec<u8>> {
    let mut res = client.get(url).send().await?.error_for_status()?;
    ensure!(res.status().is_success());
    let mut data = Vec::new();
    while let Some(bytes) = res.chunk().await? {
        ensure!(data.len() + bytes.len() <= limit);
        data.extend_from_slice(&bytes);
    }
    Ok(data)
}
async fn download_to_tempfile(
    client: &reqwest::Client,
    url: &str,
    limit: u64,
    expected_hash: &[u8],
) -> Result<tempfile::TempPath> {
    let mut res = client.get(url).send().await?.error_for_status()?;
    ensure!(res.status().is_success());
    let mut file = tempfile::Builder::new()
        .prefix("YTMD-")
        .suffix(".exe")
        .tempfile()?;
    let mut hasher = digest::Context::new(&digest::SHA256);
    let mut total: u64 = 0;
    while let Some(chunk) = res.chunk().await? {
        total = total.saturating_add(chunk.len() as u64);
        ensure!(
            total <= limit,
            "El instalador excede el tamaño máximo permitido"
        );
        hasher.update(&chunk);
        std::io::Write::write_all(&mut file, &chunk)?;
    }
    std::io::Write::flush(&mut file)?;
    file.as_file().sync_all()?;
    ensure!(hasher.finish().as_ref() == expected_hash);
    Ok(file.into_temp_path())
}
async fn download(url: &str, key: &str) -> Result<()> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(Duration::from_secs(120))
        .build()?;
    let release: Release = serde_json::from_slice(&get(&client, url, 16384).await?)?;
    let hash = release.verify(&hex(key, 32)?)?;
    if version(&release.version)? <= version(env!("CARGO_PKG_VERSION"))? {
        return Ok(());
    }
    let file = download_to_tempfile(&client, &release.url, 128 * 1024 * 1024, &hash).await?;
    *READY.lock().unwrap() = Some(Ready {
        version: release.version,
        file,
        hash,
    });
    Ok(())
}
const CHANNEL: Option<&str> = option_env!("YTMD_RELEASE_MANIFEST");
const KEY: Option<&str> = option_env!("YTMD_ED25519_PUBLIC_KEY");
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Idle,
    Checking,
    Current,
    Ready,
    Failed,
}
static STATUS: Mutex<Status> = Mutex::new(Status::Idle);
pub fn check(rt: &tokio::runtime::Handle) {
    let (Some(url), Some(key)) = (CHANNEL, KEY) else {
        return;
    };
    if !cfg!(windows) {
        return;
    }
    let mut status = STATUS.lock().unwrap();
    if matches!(*status, Status::Checking | Status::Ready) {
        return;
    }
    *status = Status::Checking;
    rt.spawn(async move {
        let downloaded = download(url, key).await;
        let ready = READY.lock().unwrap();
        let result = match downloaded {
            Ok(()) if ready.is_some() => Status::Ready,
            Ok(()) => Status::Current,
            Err(err) => {
                tracing::warn!(%err,"Actualización no disponible");
                Status::Failed
            }
        };
        *STATUS.lock().unwrap() = result;
    });
}
pub fn panel(ui: &mut egui::Ui) -> bool {
    ui.heading("Actualizaciones firmadas");
    if CHANNEL.is_none() || KEY.is_none() || !cfg!(windows) {
        ui.label("Esta compilación no tiene un canal de actualizaciones configurado.");
        return false;
    }
    let status = *STATUS.lock().unwrap();
    ui.label(match status {
        Status::Idle => "Consulta el canal de publicación.",
        Status::Checking => {
            ui.ctx().request_repaint_after(Duration::from_millis(300));
            "Comprobando la versión y la firma…"
        }
        Status::Current => "Tienes la versión más reciente.",
        Status::Ready => "Instalador verificado. Confirma la instalación en el aviso.",
        Status::Failed => {
            "No se pudo descargar o verificar la actualización. Puedes volver a intentarlo."
        }
    });
    ui.add_enabled(
        !matches!(status, Status::Checking | Status::Ready),
        egui::Button::new("Buscar actualizaciones"),
    )
    .clicked()
}
pub fn prompt(ctx: &egui::Context, hide: &mut bool) {
    let mut guard = READY.lock().unwrap();
    let Some(update) = guard.as_ref() else { return };
    let mut dismiss = false;
    egui::Window::new("Actualización verificada")
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(format!(
                "La versión {} está lista para instalar.",
                update.version
            ));
            ui.horizontal(|ui| {
                if ui.button("Cerrar y abrir instalador").clicked() {
                    *hide = false;
                    INSTALL.store(true, Ordering::Release);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                dismiss = ui.button("Más tarde").clicked();
            });
        });
    if dismiss {
        guard.take();
        *STATUS.lock().unwrap() = Status::Idle;
    }
}
pub fn install_if_requested() -> Result<()> {
    if INSTALL.load(Ordering::Acquire) {
        if let Some(r) = READY.lock().unwrap().take() {
            let bytes = std::fs::read(&r.file)?;
            ensure!(digest::digest(&digest::SHA256, &bytes).as_ref() == r.hash);
            std::process::Command::new(&r.file).spawn()?;
        }
    }
    Ok(())
}
#[test]
fn signed_channel_rejects_modified_manifest() {
    use signature::KeyPair;
    let key = signature::Ed25519KeyPair::from_seed_unchecked(&[4; 32]).unwrap();
    let mut r = Release {
        version: "3.10.0".into(),
        url: "https://example.invalid/app.exe".into(),
        sha256: "aa".repeat(32),
        signature: String::new(),
    };
    let msg = format!("{}\n{}\n{}", r.version, r.url, r.sha256);
    r.signature = key
        .sign(msg.as_bytes())
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    assert!(r.verify(key.public_key().as_ref()).is_ok());
    r.version = "9.9.9".into();
    assert!(r.verify(key.public_key().as_ref()).is_err());
    assert!(version("3.10.0").unwrap() > version("3.9.9").unwrap());
}

#[test]
fn signed_channel_rejects_downgrade_and_non_https_url() {
    use signature::KeyPair;
    let key = signature::Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let mut r = Release {
        version: "4.0.10".into(),
        url: "http://example.invalid/app.exe".into(),
        sha256: "bb".repeat(32),
        signature: String::new(),
    };
    let msg = format!("{}\n{}\n{}", r.version, r.url, r.sha256);
    r.signature = key
        .sign(msg.as_bytes())
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    assert!(r.verify(key.public_key().as_ref()).is_err());
    assert!(version("4.0.9").unwrap() <= version("4.0.10").unwrap());
}
