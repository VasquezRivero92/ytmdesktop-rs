use anyhow::{anyhow, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info};

const LOGIN_URL: &str =
    "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";

#[derive(Debug, Clone, Deserialize)]
pub struct CdpCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
}

pub fn find_chromium_browser() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
        ];
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        }
        return candidates.into_iter().find(|p| p.exists());
    }
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ];
        return candidates
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.exists());
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        for bin in [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
        ] {
            if let Ok(out) = std::process::Command::new("which").arg(bin).output() {
                if out.status.success() {
                    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !p.is_empty() {
                        return Some(PathBuf::from(p));
                    }
                }
            }
        }
        None
    }
}

fn pick_free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

pub fn build_youtube_cookie_header(cookies: &[CdpCookie]) -> Option<String> {
    let mut map: std::collections::BTreeMap<String, (String, bool)> =
        std::collections::BTreeMap::new();

    for c in cookies {
        let dom = c.domain.trim().to_ascii_lowercase();
        if dom != "youtube.com" && !dom.ends_with(".youtube.com") {
            continue;
        }
        if c.name.is_empty() {
            continue;
        }
        let is_music = dom == "music.youtube.com" || dom == ".music.youtube.com";
        let replace = match map.get(&c.name) {
            Some((_, prev_is_music)) => is_music && !*prev_is_music,
            None => true,
        };
        if replace {
            map.insert(c.name.clone(), (c.value.clone(), is_music));
        }
    }

    let has_sapisid = map.contains_key("SAPISID") || map.contains_key("__Secure-3PAPISID");
    let has_sid = map.contains_key("SID") || map.contains_key("__Secure-3PSID");

    if has_sapisid && has_sid && !map.is_empty() {
        let pairs: Vec<String> = map
            .into_iter()
            .map(|(k, (v, _))| format!("{k}={v}"))
            .collect();
        Some(pairs.join("; "))
    } else {
        None
    }
}

pub async fn run_browser_login(profile_dir: &Path) -> Result<String> {
    let browser_exe = find_chromium_browser().ok_or_else(|| {
        anyhow!("No se encontró Chrome, Edge o Brave instalado para iniciar sesión.")
    })?;

    std::fs::create_dir_all(profile_dir)
        .with_context(|| format!("No se pudo crear carpeta {}", profile_dir.display()))?;

    let port = pick_free_port()?;
    info!(browser = %browser_exe.display(), port, "Launching browser for Google sign-in");

    let mut child = tokio::process::Command::new(&browser_exe)
        .arg(format!("--remote-debugging-port={port}"))
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg("--window-size=520,740")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg(format!("--app={LOGIN_URL}"))
        .spawn()
        .with_context(|| format!("No se pudo abrir {}", browser_exe.display()))?;

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()?;
    let version_url = format!("http://127.0.0.1:{port}/json/version");

    let mut ws_url: Option<String> = None;
    for _ in 0..30 {
        if let Ok(resp) = http.get(&version_url).send().await {
            if let Ok(json) = resp.json::<Value>().await {
                if let Some(u) = json.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                    ws_url = Some(u.to_string());
                    break;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }

    let Some(ws_url) = ws_url else {
        let _ = child.kill().await;
        return Err(anyhow!(
            "No se pudo conectar al navegador de inicio de sesión."
        ));
    };

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .context("Failed to connect to browser CDP WebSocket")?;

    let mut req_id = 1u64;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);

    let result = loop {
        if tokio::time::Instant::now() >= deadline {
            break Err(anyhow!(
                "Tiempo de espera agotado (3 min) esperando el inicio de sesión."
            ));
        }

        if let Ok(Some(_status)) = child.try_wait() {
            break Err(anyhow!(
                "Se cerró la ventana del navegador antes de completar el inicio de sesión."
            ));
        }

        let cmd = json!({
            "id": req_id,
            "method": "Storage.getCookies"
        });
        req_id += 1;

        if ws
            .send(Message::Text(cmd.to_string().into()))
            .await
            .is_err()
        {
            break Err(anyhow!(
                "Se perdió la conexión con la ventana de inicio de sesión."
            ));
        }

        let got_msg = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
        if let Ok(Some(Ok(Message::Text(txt)))) = got_msg {
            if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                if let Some(cookies_val) = val.get("result").and_then(|r| r.get("cookies")) {
                    if let Ok(cookies) =
                        serde_json::from_value::<Vec<CdpCookie>>(cookies_val.clone())
                    {
                        if let Some(mut header) = build_youtube_cookie_header(&cookies) {
                            // Wait briefly so music.youtube.com finishes setting all session cookies, then re-read once
                            tokio::time::sleep(Duration::from_millis(1500)).await;
                            let final_cmd = json!({ "id": req_id, "method": "Storage.getCookies" });
                            if ws
                                .send(Message::Text(final_cmd.to_string().into()))
                                .await
                                .is_ok()
                            {
                                if let Ok(Some(Ok(Message::Text(txt2)))) =
                                    tokio::time::timeout(Duration::from_secs(2), ws.next()).await
                                {
                                    if let Ok(val2) = serde_json::from_str::<Value>(&txt2) {
                                        if let Some(cv2) =
                                            val2.get("result").and_then(|r| r.get("cookies"))
                                        {
                                            if let Ok(c2) = serde_json::from_value::<Vec<CdpCookie>>(
                                                cv2.clone(),
                                            ) {
                                                if let Some(h2) = build_youtube_cookie_header(&c2) {
                                                    header = h2;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            debug!("Captured YouTube Music session cookies from browser");
                            break Ok(header);
                        }
                    }
                }
            }
        }

        tokio::time::sleep(Duration::from_secs(1)).await;
    };

    let _ = ws.close(None).await;
    let _ = child.kill().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_cookie_header_only_when_youtube_sapisid_and_sid_present() {
        let google_only = vec![
            CdpCookie {
                name: "SID".into(),
                value: "g_sid".into(),
                domain: ".google.com".into(),
            },
            CdpCookie {
                name: "SAPISID".into(),
                value: "g_sap".into(),
                domain: ".google.com".into(),
            },
        ];
        assert!(build_youtube_cookie_header(&google_only).is_none());

        let complete = vec![
            CdpCookie {
                name: "SID".into(),
                value: "sid_val".into(),
                domain: ".youtube.com".into(),
            },
            CdpCookie {
                name: "__Secure-3PAPISID".into(),
                value: "sap_val".into(),
                domain: ".youtube.com".into(),
            },
            CdpCookie {
                name: "PREF".into(),
                value: "root_pref".into(),
                domain: ".youtube.com".into(),
            },
            CdpCookie {
                name: "PREF".into(),
                value: "music_pref".into(),
                domain: "music.youtube.com".into(),
            },
            CdpCookie {
                name: "OTHER".into(),
                value: "ignored".into(),
                domain: ".example.com".into(),
            },
        ];
        let header = build_youtube_cookie_header(&complete).unwrap();
        assert!(header.contains("SID=sid_val"));
        assert!(header.contains("__Secure-3PAPISID=sap_val"));
        assert!(header.contains("PREF=music_pref"));
        assert!(!header.contains("root_pref"));
        assert!(!header.contains("ignored"));
    }
}
