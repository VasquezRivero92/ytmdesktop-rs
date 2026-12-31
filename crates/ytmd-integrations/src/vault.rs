use anyhow::Result;
use ytmd_core::AppConfig;

const KEY_COOKIE: &str = "ytmdesktop-rs:youtube_cookie";
const KEY_OAUTH_ACCESS: &str = "ytmdesktop-rs:oauth_access_token";
const KEY_OAUTH_REFRESH: &str = "ytmdesktop-rs:oauth_refresh_token";
const KEY_OAUTH_CLIENT_SECRET: &str = "ytmdesktop-rs:oauth_client_secret";
const KEY_LISTENBRAINZ: &str = "ytmdesktop-rs:listenbrainz_token";
const KEY_LASTFM_SECRET: &str = "ytmdesktop-rs:lastfm_api_secret";
const KEY_LASTFM_SESSION: &str = "ytmdesktop-rs:lastfm_session_key";

#[cfg(windows)]
pub fn store_secret(target: &str, secret: &str) -> Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PWSTR;
    use windows::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    let mut target_w: Vec<u16> = OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut user_w: Vec<u16> = OsStr::new("ytmdesktop-rs")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut blob = secret.as_bytes().to_vec();

    let cred = CREDENTIALW {
        Flags: Default::default(),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_w.as_mut_ptr()),
        Comment: PWSTR::null(),
        LastWritten: Default::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user_w.as_mut_ptr()),
    };

    unsafe {
        CredWriteW(&cred, 0)?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn load_secret(target: &str) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    let target_w: Vec<u16> = OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();

    unsafe {
        if CredReadW(
            PCWSTR(target_w.as_ptr()),
            CRED_TYPE_GENERIC,
            0,
            &mut cred_ptr,
        )
        .is_err()
            || cred_ptr.is_null()
        {
            return None;
        }
        let cred = &*cred_ptr;
        let slice = if !cred.CredentialBlob.is_null() && cred.CredentialBlobSize > 0 {
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
        } else {
            &[]
        };
        let value = String::from_utf8(slice.to_vec()).ok();
        CredFree(cred_ptr as *const _);
        value
    }
}

#[cfg(windows)]
pub fn delete_secret(target: &str) -> Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};

    let target_w: Vec<u16> = OsStr::new(target)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, 0)?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn store_secret(_target: &str, _secret: &str) -> Result<()> {
    Ok(())
}

#[cfg(not(windows))]
pub fn load_secret(_target: &str) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn delete_secret(_target: &str) -> Result<()> {
    Ok(())
}

/// Loads sensitive credentials from OS Credential Manager into memory, migrating any legacy plaintext values.
pub fn hydrate_config_secrets(cfg: &mut AppConfig) {
    #[cfg(windows)]
    for entry in &mut cfg.integrations.companion_auth_tokens {
        if entry.token.is_empty() {
            entry.token =
                load_secret(&format!("ytmdesktop-rs:remote:{}", entry.id)).unwrap_or_default();
        }
    }
    if cfg.auth.youtube_cookie.as_deref().unwrap_or("").is_empty() {
        if let Some(s) = load_secret(KEY_COOKIE) {
            if !s.is_empty() {
                cfg.auth.youtube_cookie = Some(s);
            }
        }
    }
    if cfg
        .auth
        .oauth_access_token
        .as_deref()
        .unwrap_or("")
        .is_empty()
    {
        if let Some(s) = load_secret(KEY_OAUTH_ACCESS) {
            if !s.is_empty() {
                cfg.auth.oauth_access_token = Some(s);
            }
        }
    }
    if cfg
        .auth
        .oauth_refresh_token
        .as_deref()
        .unwrap_or("")
        .is_empty()
    {
        if let Some(s) = load_secret(KEY_OAUTH_REFRESH) {
            if !s.is_empty() {
                cfg.auth.oauth_refresh_token = Some(s);
            }
        }
    }
    if cfg.auth.oauth_client_secret.trim().is_empty() {
        if let Some(s) = load_secret(KEY_OAUTH_CLIENT_SECRET) {
            if !s.is_empty() {
                cfg.auth.oauth_client_secret = s;
            }
        }
    }
    if cfg.listenbrainz.user_token.trim().is_empty() {
        if let Some(s) = load_secret(KEY_LISTENBRAINZ) {
            if !s.is_empty() {
                cfg.listenbrainz.user_token = s;
            }
        }
    }
    if cfg.lastfm.api_secret.trim().is_empty() {
        if let Some(s) = load_secret(KEY_LASTFM_SECRET) {
            if !s.is_empty() {
                cfg.lastfm.api_secret = s;
            }
        }
    }
    if cfg.lastfm.session_key.as_deref().unwrap_or("").is_empty() {
        if let Some(s) = load_secret(KEY_LASTFM_SESSION) {
            if !s.is_empty() {
                cfg.lastfm.session_key = Some(s);
            }
        }
    }
}

/// Synchronizes sensitive credentials into the OS Credential Manager without touching the disk config file.
pub fn sync_vault_secrets(cfg: &AppConfig) -> Result<()> {
    #[cfg(not(windows))]
    let _ = cfg;
    #[cfg(windows)]
    for entry in &cfg.integrations.companion_auth_tokens {
        let key = format!("ytmdesktop-rs:remote:{}", entry.id);
        if !entry.token.is_empty() && load_secret(&key).as_deref() != Some(&entry.token) {
            store_secret(&key, &entry.token)?;
        }
    }
    #[cfg(windows)]
    for (key, value) in [
        (KEY_COOKIE, cfg.auth.youtube_cookie.as_deref()),
        (KEY_OAUTH_ACCESS, cfg.auth.oauth_access_token.as_deref()),
        (KEY_OAUTH_REFRESH, cfg.auth.oauth_refresh_token.as_deref()),
        (
            KEY_OAUTH_CLIENT_SECRET,
            Some(cfg.auth.oauth_client_secret.as_str()),
        ),
        (KEY_LISTENBRAINZ, Some(cfg.listenbrainz.user_token.as_str())),
        (KEY_LASTFM_SECRET, Some(cfg.lastfm.api_secret.as_str())),
        (KEY_LASTFM_SESSION, cfg.lastfm.session_key.as_deref()),
    ] {
        let value = value.filter(|v| !v.trim().is_empty());
        if load_secret(key).as_deref() != value {
            match value {
                Some(v) => store_secret(key, v)?,
                None => delete_secret(key)?,
            }
        }
    }
    Ok(())
}

/// Persists sensitive credentials in the OS Credential Manager and strips them from the disk copy of `AppConfig`.
pub fn save_config_with_vault(cfg: &AppConfig) -> Result<()> {
    sync_vault_secrets(cfg)?;
    cfg.save()
}
