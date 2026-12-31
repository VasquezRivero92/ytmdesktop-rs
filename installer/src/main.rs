#![cfg_attr(not(test), windows_subsystem = "windows")]

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO,
    MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_NAME: &str = "Youtube Music Desktop";
const APP_EXE_NAME: &str = "ytmdesktop.exe";
const APP_BYTES: &[u8] = include_bytes!("../../target/release/ytmdesktop.exe");

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn msg_box(title: &str, body: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    let t = to_wide(title);
    let b = to_wide(body);
    unsafe { MessageBoxW(None, PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), style) }
}

fn install_dir() -> Result<PathBuf, String> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "No se encontró la variable de entorno LOCALAPPDATA.".to_string())?;
    Ok(PathBuf::from(local_app_data).join(APP_NAME))
}

fn ps_escape(s: &str) -> String {
    s.replace('\'', "''")
}

fn run_hidden_powershell(script: &str) -> Result<(), String> {
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("No se pudo ejecutar PowerShell: {e}"))?;
    if !status.success() {
        return Err(format!("PowerShell finalizó con código: {}", status));
    }
    Ok(())
}

fn stop_running_app() {
    let _ = Command::new("taskkill.exe")
        .args(["/F", "/IM", APP_EXE_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn create_shortcuts(exe_path: &Path, work_dir: &Path) -> Result<(), String> {
    let exe_esc = ps_escape(&exe_path.to_string_lossy());
    let dir_esc = ps_escape(&work_dir.to_string_lossy());
    let name_esc = ps_escape(APP_NAME);

    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$ws = New-Object -ComObject WScript.Shell
$desktop = [Environment]::GetFolderPath('Desktop')
$programs = [Environment]::GetFolderPath('Programs')
foreach ($folder in @($desktop, $programs)) {{
    if (-not [string]::IsNullOrWhiteSpace($folder)) {{
        $lnkPath = Join-Path $folder ('{name_esc}.lnk')
        $sc = $ws.CreateShortcut($lnkPath)
        $sc.TargetPath = '{exe_esc}'
        $sc.WorkingDirectory = '{dir_esc}'
        $sc.IconLocation = '{exe_esc},0'
        $sc.Description = '{name_esc}'
        $sc.Save()
    }}
}}"#
    );
    run_hidden_powershell(&script)
}

fn remove_shortcuts() {
    let name_esc = ps_escape(APP_NAME);
    let script = format!(
        r#"$desktop = [Environment]::GetFolderPath('Desktop')
$programs = [Environment]::GetFolderPath('Programs')
foreach ($folder in @($desktop, $programs)) {{
    if (-not [string]::IsNullOrWhiteSpace($folder)) {{
        $lnkPath = Join-Path $folder ('{name_esc}.lnk')
        if (Test-Path -LiteralPath $lnkPath) {{
            Remove-Item -LiteralPath $lnkPath -Force -ErrorAction SilentlyContinue
        }}
    }}
}}"#
    );
    let _ = run_hidden_powershell(&script);
}

fn register_windows_metadata(exe_path: &Path, uninstall_path: &Path, install_dir: &Path) {
    let exe_str = exe_path.to_string_lossy();
    let uninstall_cmd = format!("\"{}\" --uninstall", uninstall_path.to_string_lossy());
    let dir_str = install_dir.to_string_lossy();
    let size_kb = ((APP_BYTES.len() / 1024).max(1)).to_string();

    let uninstall_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\YoutubeMusicDesktop";
    let entries: [(&str, &str, &str); 7] = [
        ("DisplayName", "REG_SZ", APP_NAME),
        ("DisplayVersion", "REG_SZ", env!("CARGO_PKG_VERSION")),
        ("Publisher", "REG_SZ", "Youtube Music Desktop"),
        ("InstallLocation", "REG_SZ", &dir_str),
        ("DisplayIcon", "REG_SZ", &exe_str),
        ("UninstallString", "REG_SZ", &uninstall_cmd),
        ("EstimatedSize", "REG_DWORD", &size_kb),
    ];

    for (name, ty, val) in entries {
        let _ = Command::new("reg.exe")
            .args(["add", uninstall_key, "/v", name, "/t", ty, "/d", val, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }

    let proto_key = r"HKCU\Software\Classes\ytmd";
    let _ = Command::new("reg.exe")
        .args(["add", proto_key, "/ve", "/t", "REG_SZ", "/d", "URL:YouTube Music Desktop", "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = Command::new("reg.exe")
        .args(["add", proto_key, "/v", "URL Protocol", "/t", "REG_SZ", "/d", "", "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let cmd_key = r"HKCU\Software\Classes\ytmd\shell\open\command";
    let cmd_val = format!("\"{}\" \"%1\"", exe_str);
    let _ = Command::new("reg.exe")
        .args(["add", cmd_key, "/ve", "/t", "REG_SZ", "/d", &cmd_val, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn unregister_windows_metadata() {
    for key in [
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\YoutubeMusicDesktop",
        r"HKCU\Software\Classes\ytmd",
    ] {
        let _ = Command::new("reg.exe")
            .args(["delete", key, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}

fn run_install() -> Result<(), String> {
    let dir = install_dir()?;
    let prompt = format!(
        "¿Deseas instalar {APP_NAME} en tu equipo?\n\n\
        Carpeta de instalación:\n{}\n\n\
        Se creará un acceso directo en el Escritorio y en el Menú Inicio.",
        dir.to_string_lossy()
    );
    if msg_box(&format!("Instalador — {APP_NAME}"), &prompt, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return Ok(());
    }

    stop_running_app();
    fs::create_dir_all(&dir)
        .map_err(|e| format!("No se pudo crear la carpeta de instalación: {e}"))?;

    let exe_path = dir.join(APP_EXE_NAME);
    fs::write(&exe_path, APP_BYTES)
        .map_err(|e| format!("No se pudo copiar la aplicación (cierra si está abierta): {e}"))?;

    let uninstall_path = dir.join("uninstall.exe");
    if let Ok(current_exe) = std::env::current_exe() {
        if current_exe != uninstall_path {
            let _ = fs::copy(&current_exe, &uninstall_path);
        }
    }

    create_shortcuts(&exe_path, &dir)?;
    register_windows_metadata(&exe_path, &uninstall_path, &dir);

    let done = format!(
        "{APP_NAME} se instaló correctamente y se creó el acceso directo en el Escritorio y Menú Inicio.\n\n\
        ¿Deseas abrir la aplicación ahora?"
    );
    if msg_box(&format!("Instalación completada — {APP_NAME}"), &done, MB_YESNO | MB_ICONINFORMATION)
        == IDYES
    {
        let _ = Command::new(&exe_path)
            .current_dir(&dir)
            .spawn();
    }
    Ok(())
}

fn run_uninstall() -> Result<(), String> {
    let prompt = format!("¿Deseas desinstalar {APP_NAME} y eliminar sus accesos directos?");
    if msg_box(&format!("Desinstalador — {APP_NAME}"), &prompt, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return Ok(());
    }

    stop_running_app();
    remove_shortcuts();
    unregister_windows_metadata();

    let dir = install_dir()?;
    let exe_path = dir.join(APP_EXE_NAME);
    if exe_path.exists() {
        let _ = fs::remove_file(&exe_path);
    }

    let cleanup_cmd = format!(
        "ping 127.0.0.1 -n 3 > nul & rd /s /q \"{}\"",
        dir.to_string_lossy()
    );
    let _ = Command::new("cmd.exe")
        .args(["/C", &cleanup_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    msg_box(
        &format!("Desinstalación completada — {APP_NAME}"),
        &format!("{APP_NAME} se desinstaló correctamente."),
        MB_OK | MB_ICONINFORMATION,
    );
    Ok(())
}

fn main() {
    let is_uninstall = std::env::args().any(|a| a.eq_ignore_ascii_case("--uninstall"));
    let res = if is_uninstall {
        run_uninstall()
    } else {
        run_install()
    };
    if let Err(err) = res {
        msg_box(&format!("Error — {APP_NAME}"), &err, MB_OK | MB_ICONERROR);
    }
}
