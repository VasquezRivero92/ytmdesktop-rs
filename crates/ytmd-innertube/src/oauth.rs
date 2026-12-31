use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use ytmd_core::OAuthTokens;

const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const YOUTUBE_SCOPE: &str = "https://www.googleapis.com/auth/youtube";

#[derive(Debug, Clone)]
pub struct OAuthState {
    pub client_id: String,
    pub client_secret: String,
    pub tokens: OAuthTokens,
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn generate_pkce() -> (String, String) {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let verifier = URL_SAFE_NO_PAD.encode(bytes);
    let mut hasher = Sha256::new();
    hasher.update(verifier.as_bytes());
    let challenge = URL_SAFE_NO_PAD.encode(hasher.finalize());
    (verifier, challenge)
}

pub fn generate_random_state() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn build_google_auth_url(
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let mut u = url::Url::parse(GOOGLE_AUTH_URL).expect("valid auth URL");
    u.query_pairs_mut()
        .append_pair("client_id", client_id.trim())
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", YOUTUBE_SCOPE)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .append_pair("state", state)
        .append_pair("code_challenge", code_challenge)
        .append_pair("code_challenge_method", "S256");
    u.to_string()
}

pub fn parse_callback_query(request_line: &str) -> Result<(String, String)> {
    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| anyhow!("Invalid HTTP request line"))?;
    let parsed = url::Url::parse(&format!("http://127.0.0.1{path}"))
        .context("Failed to parse OAuth callback URL")?;

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            _ => {}
        }
    }

    if let Some(err) = error {
        return Err(anyhow!("Google OAuth error: {err}"));
    }

    let code = code.ok_or_else(|| anyhow!("Missing 'code' in OAuth callback"))?;
    let state = state.ok_or_else(|| anyhow!("Missing 'state' in OAuth callback"))?;
    Ok((code, state))
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    error: Option<String>,
    error_description: Option<String>,
}

pub async fn run_local_oauth_flow<F>(
    http: &reqwest::Client,
    client_id: &str,
    client_secret: &str,
    open_browser: F,
) -> Result<OAuthTokens>
where
    F: FnOnce(&str) -> std::io::Result<()>,
{
    let client_id = client_id.trim();
    let client_secret = client_secret.trim();
    if client_id.is_empty() {
        return Err(anyhow!(
            "Falta el OAuth Client ID. Configúralo en Cuenta YTM antes de iniciar sesión."
        ));
    }

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .context("Failed to bind local OAuth callback server")?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let (verifier, challenge) = generate_pkce();
    let expected_state = generate_random_state();
    let auth_url = build_google_auth_url(client_id, &redirect_uri, &expected_state, &challenge);

    open_browser(&auth_url).context("No se pudo abrir el navegador web")?;

    let (code, got_state) = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let (mut socket, _) = listener.accept().await?;
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await?;
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");

            // Ignore favicon or unrelated browser requests
            if !first_line.contains("/callback") {
                let _ = socket
                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                    .await;
                continue;
            }

            let res = parse_callback_query(first_line);
            let (status, msg) = match &res {
                Ok(_) => (
                    "200 OK",
                    "Sesión iniciada correctamente en YouTube Music Desktop. Ya puedes cerrar esta pestaña.",
                ),
                Err(e) => ("400 Bad Request", e.to_string().leak() as &str),
            };

            let html = format!(
                "<!doctype html><html><head><meta charset='utf-8'><title>YouTube Music Desktop</title>\
                 <style>body{{background:#030303;color:#fff;font-family:sans-serif;display:flex;\
                 align-items:center;justify-content:center;height:100vh;margin:0;}}\
                 .card{{background:#181818;padding:32px;border-radius:12px;border:1px solid #333;text-align:center;max-width:420px;}}\
                 h2{{color:#ff0000;margin-top:0;}}</style></head>\
                 <body><div class='card'><h2>YouTube Music Desktop</h2><p>{msg}</p></div></body></html>"
            );
            let http_resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = socket.write_all(http_resp.as_bytes()).await;
            let _ = socket.shutdown().await;
            return res;
        }
    })
    .await
    .map_err(|_| anyhow!("Tiempo de espera agotado (3 min) esperando confirmación en el navegador."))??;

    if got_state != expected_state {
        return Err(anyhow!("OAuth state mismatch"));
    }

    let mut form = vec![
        ("code", code.as_str()),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri.as_str()),
        ("code_verifier", verifier.as_str()),
        ("grant_type", "authorization_code"),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret));
    }

    let token_resp: TokenEndpointResponse = http
        .post(GOOGLE_TOKEN_URL)
        .form(&form)
        .send()
        .await
        .context("Failed to exchange OAuth authorization code")?
        .json()
        .await
        .context("Invalid JSON from Google token endpoint")?;

    if let Some(err) = token_resp.error {
        let desc = token_resp.error_description.unwrap_or_default();
        return Err(anyhow!("Token exchange error ({err}): {desc}"));
    }

    let expires_in = token_resp.expires_in.unwrap_or(3600);
    Ok(OAuthTokens {
        access_token: token_resp.access_token,
        refresh_token: token_resp.refresh_token,
        expires_at: now_unix_secs() + expires_in,
    })
}

pub async fn refresh_oauth_token(
    http: &reqwest::Client,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<OAuthTokens> {
    refresh_oauth_token_at(
        http,
        GOOGLE_TOKEN_URL,
        client_id,
        client_secret,
        refresh_token,
    )
    .await
}

pub async fn refresh_oauth_token_at(
    http: &reqwest::Client,
    token_url: &str,
    client_id: &str,
    client_secret: &str,
    refresh_token: &str,
) -> Result<OAuthTokens> {
    let mut form = vec![
        ("client_id", client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret));
    }

    let raw_resp = http
        .post(token_url)
        .form(&form)
        .send()
        .await
        .context("OAuth token refresh request failed")?;
    let status = raw_resp.status();
    let body_bytes = raw_resp
        .bytes()
        .await
        .context("Failed to read OAuth token refresh response")?;
    if !status.is_success() {
        if let Ok(err_resp) = serde_json::from_slice::<TokenEndpointResponse>(&body_bytes) {
            if let Some(err) = err_resp.error {
                let desc = err_resp.error_description.unwrap_or_default();
                return Err(anyhow!("Token refresh HTTP {status} ({err}): {desc}"));
            }
        }
        return Err(anyhow!("Token refresh failed with HTTP {status}"));
    }

    let resp: TokenEndpointResponse = serde_json::from_slice(&body_bytes)
        .context("Invalid JSON from OAuth token refresh endpoint")?;

    if let Some(err) = resp.error {
        let desc = resp.error_description.unwrap_or_default();
        return Err(anyhow!("Token refresh error ({err}): {desc}"));
    }

    let expires_in = resp.expires_in.unwrap_or(3600);
    Ok(OAuthTokens {
        access_token: resp.access_token,
        refresh_token: resp
            .refresh_token
            .filter(|rt| !rt.trim().is_empty())
            .or_else(|| Some(refresh_token.to_string())),
        expires_at: now_unix_secs() + expires_in,
    })
}

pub fn parse_iso8601_duration(iso: &str) -> u64 {
    let s = iso.trim();
    let Some(rest) = s.strip_prefix("PT") else {
        return 0;
    };
    let mut total = 0u64;
    let mut num = String::new();
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else {
            let val = num.parse::<u64>().unwrap_or(0);
            num.clear();
            match ch {
                'H' => total += val * 3600,
                'M' => total += val * 60,
                'S' => total += val,
                _ => {}
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_and_auth_url_are_valid() {
        let (verifier, challenge) = generate_pkce();
        assert!(verifier.len() >= 40);
        assert!(!challenge.is_empty());

        let url = build_google_auth_url(
            "my-client-id.apps.googleusercontent.com",
            "http://127.0.0.1:54321/callback",
            "state123",
            &challenge,
        );
        assert!(url.contains("accounts.google.com/o/oauth2/v2/auth"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=state123"));
    }

    #[test]
    fn parses_callback_code_and_state() {
        let line = "GET /callback?state=abc&code=4%2F0AfJoh&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube HTTP/1.1";
        let (code, state) = parse_callback_query(line).unwrap();
        assert_eq!(state, "abc");
        assert_eq!(code, "4/0AfJoh");
    }

    #[test]
    fn parses_iso8601_durations() {
        assert_eq!(parse_iso8601_duration("PT3M22S"), 202);
        assert_eq!(parse_iso8601_duration("PT1H2M3S"), 3723);
        assert_eq!(parse_iso8601_duration("PT45S"), 45);
    }
}
