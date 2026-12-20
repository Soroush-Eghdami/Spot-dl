# Package the release binary and its sidecars into a portable ZIP.
param(
  [string]$Version = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$releaseDir = Join-Path $root "Tauri\src-tauri\target\release"
if (-not $Version) {
  $conf = Get-Content (Join-Path $root "Tauri\src-tauri\tauri.conf.json") -Raw | ConvertFrom-Json
  $Version = $conf.version
}

$required = @("SpotifyDL.exe", "yt-dlp.exe", "ffmpeg.exe")
foreach ($file in $required) {
  $path = Join-Path $releaseDir $file
  if (-not (Test-Path $path)) {
    throw "Missing $file in $releaseDir. Run 'npx tauri build' first."
  }
}

$portableRoot = Join-Path $releaseDir "bundle\portable"
$folderName = "SpotifyDL-portable-$Version-x64"
$stageDir = Join-Path $portableRoot $folderName
if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $stageDir "licenses") | Out-Null

foreach ($file in $required) {
  Copy-Item (Join-Path $releaseDir $file) (Join-Path $stageDir $file) -Force
}
Copy-Item (Join-Path $root "LICENSE") (Join-Path $stageDir "LICENSE") -Force
Copy-Item (Join-Path $root "THIRD-PARTY-NOTICES.md") (Join-Path $stageDir "THIRD-PARTY-NOTICES.md") -Force
Copy-Item (Join-Path $root "licenses\FFmpeg-GPL-3.0.txt") (Join-Path $stageDir "licenses\FFmpeg-GPL-3.0.txt") -Force

$readme = @"
SpotifyDL $Version (portable, Windows x64)

1. Extract this folder somewhere you can write to.
2. Run SpotifyDL.exe. WebView2 Runtime is required (included with Windows 10/11).
3. Downloaded audio files and settings are saved per the app's settings.

Keep yt-dlp.exe and ffmpeg.exe next to SpotifyDL.exe. They are bundled here
under their own licenses; see THIRD-PARTY-NOTICES.md and the licenses folder.
For music you own or have permission to download. Spotify metadata is read
from the public embed page; use personal-use only.
"@
Set-Content -Path (Join-Path $stageDir "README.txt") -Value $readme -Encoding utf8

$zipPath = Join-Path $portableRoot "$folderName.zip"
if (Test-Path $zipPath) { Remove-Item -Force $zipPath }
$tar = Get-Command tar.exe -ErrorAction SilentlyContinue
if ($tar) {
  & $tar.Source -a -c -f $zipPath -C $portableRoot $folderName
  if ($LASTEXITCODE -ne 0) { throw "tar failed to create $zipPath" }
} else {
  Compress-Archive -Path $stageDir -DestinationPath $zipPath -CompressionLevel Optimal
}

$mb = [math]::Round((Get-Item $zipPath).Length / 1MB, 1)
Write-Host "Portable package ready: $zipPath ($mb MB)"
