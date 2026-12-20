# Download the yt-dlp sidecar used by the Rust backend during development.
$ErrorActionPreference = "Stop"

$root = Split-Path $PSScriptRoot -Parent
$dest = Join-Path $root "backend-rs\vendor"
New-Item -ItemType Directory -Force -Path $dest | Out-Null

$out = Join-Path $dest "yt-dlp.exe"
Invoke-WebRequest "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe" -OutFile $out

Write-Host "yt-dlp ready at $out"
