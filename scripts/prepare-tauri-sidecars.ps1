param(
  [string]$YtDlp = "",
  [string]$Ffmpeg = "",
  [string]$TargetTriple = "x86_64-pc-windows-msvc"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$outDir = Join-Path $root "Tauri\src-tauri\binaries"
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

function Resolve-YtDlp {
  if ($YtDlp -and (Test-Path $YtDlp)) { return (Resolve-Path $YtDlp).Path }
  if ($env:YTDLP_PATH -and (Test-Path $env:YTDLP_PATH)) { return (Resolve-Path $env:YTDLP_PATH).Path }
  $vendor = Join-Path $root "backend-rs\vendor\yt-dlp.exe"
  if (-not (Test-Path $vendor)) {
    & (Join-Path $PSScriptRoot "fetch-ytdlp.ps1")
  }
  if (-not (Test-Path $vendor)) { throw "yt-dlp.exe was not found. Run scripts/fetch-ytdlp.ps1 first." }
  return $vendor
}

function Resolve-Ffmpeg {
  if ($Ffmpeg -and (Test-Path $Ffmpeg)) { return (Resolve-Path $Ffmpeg).Path }
  if ($env:FFMPEG_PATH -and (Test-Path $env:FFMPEG_PATH)) { return (Resolve-Path $env:FFMPEG_PATH).Path }
  $command = Get-Command ffmpeg -ErrorAction SilentlyContinue
  if (-not $command) { throw "ffmpeg was not found. Install it or set FFMPEG_PATH." }

  # Scoop installs a small shim in scoop\shims; the real binary lives in
  # scoop\apps\ffmpeg\current\bin. Bundling the shim would not work elsewhere.
  $source = $command.Source
  if ((Split-Path $source -Parent) -ieq (Join-Path $env:USERPROFILE "scoop\shims")) {
    $scoopRoot = Split-Path (Split-Path $source -Parent) -Parent
    $real = Join-Path $scoopRoot "apps\ffmpeg\current\bin\ffmpeg.exe"
    if (Test-Path $real) { return $real }
  }
  return $source
}

function Copy-Sidecar([string]$source, [string]$name) {
  $dest = Join-Path $outDir $name
  $srcInfo = Get-Item $source
  if (Test-Path $dest) {
    $destInfo = Get-Item $dest
    if ($destInfo.Length -eq $srcInfo.Length -and $destInfo.LastWriteTimeUtc -ge $srcInfo.LastWriteTimeUtc) {
      Write-Host "up to date: $name"
      return
    }
  }
  Copy-Item -Force $source $dest
  $mb = [math]::Round((Get-Item $dest).Length / 1MB, 1)
  Write-Host "copied $source -> $dest ($mb MB)"
}

$ytdlpSource = Resolve-YtDlp
$ffmpegSource = Resolve-Ffmpeg
Copy-Sidecar $ytdlpSource "yt-dlp-$TargetTriple.exe"
Copy-Sidecar $ffmpegSource "ffmpeg-$TargetTriple.exe"

Write-Host "Sidecars ready in $outDir"
Write-Host "Note: yt-dlp is Unlicense; ffmpeg builds are usually GPL/LGPL. Check the ffmpeg license before redistributing."
