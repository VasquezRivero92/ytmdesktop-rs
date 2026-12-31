//! Offline publisher utility. The signing key stays outside the application.
use anyhow::{ensure, Context, Result};
use ring::{
    digest,
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn manifest(key: &Ed25519KeyPair, url: &str, installer: &[u8]) -> Result<serde_json::Value> {
    let parsed = reqwest::Url::parse(url)?;
    ensure!(
        parsed.scheme() == "https"
            && parsed.username().is_empty()
            && parsed.password().is_none()
            && !url.contains(['\n', '\r']),
        "Se requiere una dirección HTTPS pública"
    );
    ensure!(
        installer.starts_with(b"MZ"),
        "Se esperaba el instalador de Windows"
    );
    let version = env!("CARGO_PKG_VERSION");
    let sha256 = hex(digest::digest(&digest::SHA256, installer).as_ref());
    let signature = hex(key
        .sign(format!("{version}\n{url}\n{sha256}").as_bytes())
        .as_ref());
    Ok(serde_json::json!({ "version":version,"url":url,"sha256":sha256,"signature":signature }))
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args
        .next()
        .context("Falta la ruta de la clave Ed25519 PKCS#8 o --generate-key")?;
    if first == "--generate-key" {
        let out = args
            .next()
            .context("Falta la ruta de salida para la clave privada .der")?;
        let rng = SystemRandom::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&rng)
            .map_err(|_| anyhow::anyhow!("No se pudo generar la clave Ed25519"))?;
        let key = Ed25519KeyPair::from_pkcs8(doc.as_ref())
            .map_err(|_| anyhow::anyhow!("Clave generada inválida"))?;
        if let Some(parent) = std::path::Path::new(&out).parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut file = std::fs::File::create_new(&out)?;
        std::io::Write::write_all(&mut file, doc.as_ref())?;
        println!("{}", hex(key.public_key().as_ref()));
        return Ok(());
    }
    let path = first;
    let url = args.next().context("Falta la URL del instalador")?;
    let key = Ed25519KeyPair::from_pkcs8(&std::fs::read(path)?)
        .map_err(|_| anyhow::anyhow!("Clave incompatible"))?;
    let trusted =
        option_env!("YTMD_ED25519_PUBLIC_KEY").context("Compila con la clave pública del canal")?;
    ensure!(
        trusted.eq_ignore_ascii_case(&hex(key.public_key().as_ref())),
        "Clave diferente a la del canal"
    );
    let setup = format!(
        "dist/YoutubeMusicDesktop-Setup-{}.exe",
        env!("CARGO_PKG_VERSION")
    );
    let data = manifest(&key, &url, &std::fs::read(setup)?)?;
    let path = format!("dist/release-{}.json", env!("CARGO_PKG_VERSION"));
    let mut file = std::fs::File::create_new(path)?;
    serde_json::to_writer_pretty(&mut file, &data)?;
    Ok(())
}
#[test]
fn publisher_format() {
    let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
    assert!(manifest(&key, "http://example.invalid/app.exe", b"MZ").is_err());
    let data = manifest(&key, "https://example.invalid/app.exe", b"MZ").unwrap();
    let msg = format!(
        "{}\n{}\n{}",
        env!("CARGO_PKG_VERSION"),
        "https://example.invalid/app.exe",
        data["sha256"].as_str().unwrap()
    );
    assert_eq!(data["signature"], hex(key.sign(msg.as_bytes()).as_ref()));
}
