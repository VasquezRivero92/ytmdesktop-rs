$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    $metadata = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $version = ($metadata.packages | Where-Object { $_.name -eq "ytmd-app" }).version
    $installer = cargo metadata --manifest-path installer/Cargo.toml --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if (!$version -or $installer.packages[0].version -ne $version) {
        throw "La versión de la aplicación y del instalador debe coincidir."
    }

    Write-Host "Compilando Youtube Music Desktop (release)..." -ForegroundColor Cyan
    cargo build --release --locked -p ytmd-app
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "Compilando instalador nativo..." -ForegroundColor Cyan
    cargo build --release --locked --manifest-path installer\Cargo.toml
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $distDir = Join-Path $root "dist"
    New-Item -ItemType Directory -Path $distDir -Force | Out-Null

    $srcExe = Join-Path $root "installer\target\release\YoutubeMusicDesktop-Setup.exe"
    $dstExe = Join-Path $distDir "YoutubeMusicDesktop-Setup-$version.exe"
    Copy-Item -LiteralPath $srcExe -Destination $dstExe -Force

    $portable = Join-Path $distDir "ytmdesktop-$version.exe"
    Copy-Item -LiteralPath (Join-Path $root "target/release/ytmdesktop.exe") -Destination $portable -Force
    $checksums = foreach ($file in @($dstExe, $portable)) {
        $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $(Split-Path -Leaf $file)"
    }
    Set-Content -LiteralPath (Join-Path $distDir "SHA256-$version.txt") -Value $checksums -Encoding ascii
    Write-Host "Instalador generado en $dstExe" -ForegroundColor Green
} finally {
    Pop-Location
}
