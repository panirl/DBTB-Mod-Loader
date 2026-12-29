# Build the Windows release locally: portable zip + Inno Setup installer.
# Usage:  powershell -File scripts\build-release.ps1 [-Version 1.2.3]
param([string]$Version = "")

$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)

if (-not $Version) {
    $m = Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1
    $Version = $m.Matches[0].Groups[1].Value
}
Write-Host "building DBTB Mod Loader $Version"

cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

New-Item -ItemType Directory -Force -Path dist | Out-Null
$stage = "dist\portable\DBTB Mod Loader"
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item target\release\dbtb-mod-loader.exe $stage\ -Force
Copy-Item README.md $stage\ -Force
$zip = "dist\DBTB-Mod-Loader-$Version-portable.zip"
Compress-Archive -Path "$stage\*" -DestinationPath $zip -Force
Write-Host "wrote $zip"

$iscc = "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
if (Test-Path $iscc) {
    & $iscc /DMyAppVersion=$Version installer\dbtb-mod-loader.iss
    Write-Host "installer written to dist\DBTB-Mod-Loader-Setup-$Version.exe"
} else {
    Write-Warning "Inno Setup 6 not found - installer skipped (portable zip is ready)"
}

# Publish to GitHub releases (only works for panirl):
#   git add -A; git commit -m "release v$Version"; git push
#   git tag v$Version; git push origin v$Version
