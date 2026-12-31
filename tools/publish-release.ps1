param(
    [string]$Repo = "VasquezRivero92/ytmdesktop-rs",
    [string]$KeyDir = (Join-Path $env:USERPROFILE ".ytmd-release-keys"),
    [string]$Notes = "",
    [switch]$SkipUpload
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $privKey = Join-Path $KeyDir "ytmd-ed25519-private.der"
    $pubKeyFile = Join-Path $KeyDir "ytmd-ed25519-public.hex"

    if (!(Test-Path -LiteralPath $privKey)) {
        throw "No se encontró la clave privada Ed25519 en: $privKey"
    }
    if (!(Test-Path -LiteralPath $pubKeyFile)) {
        throw "No se encontró la clave pública Ed25519 en: $pubKeyFile"
    }

    $pubKey = (Get-Content -LiteralPath $pubKeyFile -Raw).Trim()
    if ($pubKey.Length -ne 64) {
        throw "La clave pública en $pubKeyFile debe tener 64 caracteres hexadecimales."
    }

    $metadata = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $version = ($metadata.packages | Where-Object { $_.name -eq "ytmd-app" }).version
    $tag = "v$version"

    $manifestUrl = "https://github.com/$Repo/releases/latest/download/release.json"
    $installerUrl = "https://github.com/$Repo/releases/download/$tag/YoutubeMusicDesktop-Setup-$version.exe"

    $env:YTMD_RELEASE_MANIFEST = $manifestUrl
    $env:YTMD_ED25519_PUBLIC_KEY = $pubKey

    Write-Host "Canal configurado: $manifestUrl" -ForegroundColor Cyan
    Write-Host "Compilando v$version con canal de actualizaciones firmadas..." -ForegroundColor Cyan

    & (Join-Path $root "installer\build-installer.ps1")
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $versionManifest = Join-Path $root "dist\release-$version.json"
    $latestManifest = Join-Path $root "dist\release.json"
    if (Test-Path -LiteralPath $versionManifest) {
        Remove-Item -LiteralPath $versionManifest -Force
    }

    Write-Host "Firmando manifiesto de actualización para $tag..." -ForegroundColor Cyan
    cargo run --release --locked -p ytmd-app --example sign_release -- $privKey $installerUrl
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Copy-Item -LiteralPath $versionManifest -Destination $latestManifest -Force
    Write-Host "Manifiesto firmado generado en $latestManifest" -ForegroundColor Green

    if ($SkipUpload) {
        Write-Host "SkipUpload activo: no se subió el release a GitHub." -ForegroundColor Yellow
        return
    }

    $setupExe = Join-Path $root "dist\YoutubeMusicDesktop-Setup-$version.exe"
    $portableExe = Join-Path $root "dist\ytmdesktop-$version.exe"
    $shaFile = Join-Path $root "dist\SHA256-$version.txt"
    $shaContent = (Get-Content -LiteralPath $shaFile -Raw).Trim()

    if ([string]::IsNullOrWhiteSpace($Notes)) {
        $Notes = @"
## YouTube Music Desktop App (``ytmdesktop-rs``) $tag para Windows

Aplicación de escritorio **100% nativa en Rust** para YouTube Music — sin Electron, sin Chromium y sin WebView.

### Descargas incluidas
- **``YoutubeMusicDesktop-Setup-$version.exe``** — Instalador nativo para Windows (con canal de actualizaciones firmadas activo).
- **``ytmdesktop-$version.exe``** — Ejecutable portable.
- **``SHA256-$version.txt``** — Sumas de verificación SHA-256.
- **``release.json``** — Manifiesto firmado Ed25519 para el actualizador integrado.

### Verificación SHA-256
``````text
$shaContent
``````
"@
    }

    Write-Host "Creando borrador de GitHub Release $tag en $Repo..." -ForegroundColor Cyan
    gh release create $tag $shaFile $latestManifest `
        --repo $Repo `
        --title "$tag — YouTube Music Desktop (Windows)" `
        --notes $Notes `
        --draft
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    foreach ($bin in @($setupExe, $portableExe)) {
        Write-Host "Subiendo $(Split-Path -Leaf $bin)..." -ForegroundColor Cyan
        gh release upload $tag $bin --repo $Repo --clobber
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }

    Write-Host "Publicando Release $tag como Latest..." -ForegroundColor Cyan
    gh release edit $tag --repo $Repo --draft=false --latest
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "Release $tag publicado correctamente." -ForegroundColor Green
} finally {
    Pop-Location
}
