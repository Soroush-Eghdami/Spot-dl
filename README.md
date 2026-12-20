# SpotifyDL

A dark, warm desktop app for turning Spotify links into local audio files.
Built with **Tauri v2 + Rust + React**, with `yt-dlp` and `ffmpeg` bundled as
sidecars.

| Idle | Resolved | Downloading | Done |
|------|----------|-------------|------|
| ![idle](docs/screenshots/idle.png) | ![resolved](docs/screenshots/resolved.png) | ![downloading](docs/screenshots/downloading.png) | ![done](docs/screenshots/done.png) |

## Features

- Paste Spotify track, album, playlist and artist links and resolve them
  through the public embed page — no Spotify account or API key needed.
- Pick tracks, choose format / bitrate / audio source, threads and filename
  template.
- Per-track progress with speed and ETA, cooperative cancel, skip-existing.
- Writes title, artist, album (when known), year, track number and cover art
  into the finished file; tagging happens before files move into place.
- Single small Rust app: no Node runtime, no Python backend, no child engine
  process. `yt-dlp.exe` and `ffmpeg.exe` ship next to the app.
- Settings in Tauri's app-config directory; the Spotify client secret is
  stored in the OS keychain, never in plain JSON.
- Lightweight Rust engine library (`spotdl_backend`) with a thin stdin/stdout
  wrapper for headless testing and the archived Electron app.

## Download and install

Grab the latest release from
[Releases](https://github.com/Soroush-Eghdami/Spot-dl-electron/releases/latest):

- **`SpotifyDL_2.0.0_x64-setup.exe`** — NSIS installer (per-user install).
- **`SpotifyDL_2.0.0_x64_en-US.msi`** — MSI installer.
- **`SpotifyDL-portable-2.0.0-x64.zip`** — portable folder: extract it and run
  `SpotifyDL.exe`. Keep `yt-dlp.exe` and `ffmpeg.exe` next to it.

Windows 10/11 with the WebView2 Runtime (preinstalled on modern Windows) is
required. The sidecars are bundled in the installer and portable ZIP, so
nothing else needs to be installed.

## Why I rewrote it in Rust

The first version was Electron + React + a Python `spotdl` backend. It worked,
but it shipped a browser, a Node main process and a Python runtime (packaged
with PyInstaller) to do what is mostly orchestration, and it sat at roughly
**625 MB idle** in Task Manager.

The rewrite keeps the same warm React UI and the same data shapes, but removes
the bundled Chromium, Node main process and Python backend. The app now runs on
the shared system WebView2 plus a single small Rust process (about **460 MB
idle** including WebView2 on this machine, with the app process itself around
25 MB, down from 625 MB):

- **One app process, direct calls.** Tauri commands call `spotdl_backend`
  functions in-process; progress travels over a bounded channel and Tauri
  events. The old JSON-lines protocol is still kept as a thin wrapper binary
  for testing.
- **Type-checked boundary.** Commands, events, settings and download options
  are Rust enums/structs and TypeScript types generated/kept in sync by hand,
  so a protocol typo fails at compile time instead of at runtime.
- **Less surface configured by hand.** Tauri provides the window, IPC,
  capabilities, updater/bundler-friendly packaging and OS keychain access via
  `keyring`.
- **The hard parts stayed external.** Audio extraction still uses `yt-dlp` and
  `ffmpeg` sidecars; rewriting YouTube extraction in Rust would be brittle.

## How it works

```text
SpotifyDL.exe (Tauri v2, Rust shell)
  ├── React + Vite UI
  │     window.api ── invoke() / listen("backend:event") ──▶ Tauri commands
  ├── spotdl_backend library (Rust)
  │     parse links → embed metadata → match on YouTube/SoundCloud
  │     → yt-dlp download → ffmpeg convert → lofty tags + cover
  └── sidecars next to the exe: yt-dlp.exe, ffmpeg.exe

Spotify public embed page ── metadata (tracks, albums, playlists, artists)
YouTube / SoundCloud       ── audio search and download
```

1. **Resolve.** Links are normalized, then the public Spotify embed page is
   fetched with retries and parsed into `SongMeta` records and `Collection`
   summaries.
2. **Match.** `yt-dlp --dump-json "ytsearch5:<artist> <title>"` (or SoundCloud
   search) returns candidates; `matcher.rs` scores duration, title/artist
   overlap and junk-word penalties.
3. **Download.** A `JoinSet` runs tracks with a semaphore capped by `threads`
   (1–16). `yt-dlp` downloads to a temp folder; `ffmpeg` converts; `lofty`
   writes tags and artwork; the finished file moves to `outputDir` following
   the filename template.
4. **Report.** Every state change is a typed `Event`; the Tauri shell forwards
   it to the UI on `backend:event`. Cancel sets a flag, kills running child
   processes and sends `complete` with `cancelled: true`.

## Settings and secrets

Stored in Tauri's app-config directory (Windows:
`%APPDATA%\com.soroush.spotifydl\settings.json`). The Spotify client secret is
removed from that JSON and stored in the OS keychain (Windows Credential
Manager, macOS Keychain, Secret Service on Linux) under service
`com.soroush.spotifydl`, account `spotify-client-secret`. Saving an empty
secret deletes the entry. The Rust engine still ignores Spotify credentials;
they are stored only for the UI.

| Setting | Behaviour |
|---------|-----------|
| `format` | `mp3`, `m4a`, `flac`, `wav`, `ogg`, `opus` via `yt-dlp --audio-format` |
| `bitrate` | `128k`, `192k`, `256k`, `320k` for lossy formats; ignored for `flac`/`wav` |
| `audioProvider` | `youtube-music` and `youtube` use YouTube search (`ytsearch`) for now; `soundcloud` uses SoundCloud search (`scsearch`). `bandcamp` and `piped` are not supported yet and return a clear error. |
| `outputDir` | Where finished files go; defaults to `~/Downloads/SpotifyDL` |
| `overwrite` | `skip` keeps existing files, `force` replaces them |
| `threads` | 1–16 tracks downloaded at once |
| `skipAlbumArt` | Skips downloading and embedding the cover image |
| `generateLrc` | **Not yet supported** in the Rust engine (postponed to stretch goals). Accepted and ignored. |
| `output` | Filename template with `{artists}`, `{artist}`, `{title}`, `{album}`, `{year}`, `{track-number}`, `{output-ext}`, `{ext}` |
| Spotify credentials | Ignored by the engine; no official Spotify API is used |

Known metadata limits come from the embed page: standalone track links have no
album name, album links have no release year, and playlist tracks use the
playlist cover with no album.

Transient network failures (timeouts, dropped connections, HTTP 5xx, YouTube's
bot check) are retried with short backoff; downloads with no output for 60
seconds are stopped. Missing `yt-dlp` or `ffmpeg` shows a clear error instead of
crashing the engine.

## Size comparison

| Build | Size |
|-------|------|
| Electron 1.0.0 portable `.exe` | 139.8 MB |
| Electron 1.0.0 NSIS setup | 153.1 MB |
| Electron 1.0.0 unpacked folder | 472.8 MB |
| Tauri 2.0.0 portable ZIP (exe + yt-dlp + ffmpeg) | 111.7 MB |
| Tauri 2.0.0 NSIS setup | 85.6 MB |
| Tauri 2.0.0 MSI | 111.7 MB |
| Tauri 2.0.0 app binary | 6.0 MB |

Sizes are for the published v2.0.0 release assets (latest full ffmpeg sidecar);
a local build using ffmpeg 8.0.1 full was about 102 MB / 77.3 MB / 102 MB.

The Electron build relied on a separately installed `ffmpeg` and `yt-dlp`;
the Tauri release bundles both sidecars (including GPL ffmpeg), so the
download is larger than the app binary alone.

## Build from source

Requirements:

- Windows 10/11 x64, WebView2 Runtime and MSVC build tools
- **Node 22+** and npm
- **Rust** stable toolchain
- **ffmpeg** and **yt-dlp** locally once, to stage the sidecars

Prepare sidecars (both are gitignored; `prepare-tauri-sidecars.ps1` fetches
`yt-dlp` if needed and resolves the real `ffmpeg.exe`, not a scoop shim):

```powershell
pwsh scripts/fetch-ytdlp.ps1
pwsh scripts/prepare-tauri-sidecars.ps1
```

Install the frontend and run the app or checks:

```powershell
cd Tauri
npm ci
npm run tauri dev

npm run typecheck
npm run build
```

```powershell
cd Tauri/src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test keychain_roundtrip -- --ignored   # touches the real OS keychain
```

Build installers and the portable ZIP:

```powershell
cd Tauri
npx tauri build
npm run portable
```

Outputs land in:

- `Tauri/src-tauri/target/release/bundle/nsis/SpotifyDL_2.0.0_x64-setup.exe`
- `Tauri/src-tauri/target/release/bundle/msi/SpotifyDL_2.0.0_x64_en-US.msi`
- `Tauri/src-tauri/target/release/bundle/portable/SpotifyDL-portable-2.0.0-x64.zip`

Headless engine wrapper:

```powershell
cd backend-rs
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

CI (`.github/workflows/ci.yml`) runs engine and desktop checks on push/PR.
Pushing a `v*` tag triggers `.github/workflows/release.yml`, which builds the
Windows bundles and publishes them as a GitHub release.

## Project structure

| Path | What it is |
|------|------------|
| `Tauri/` | Desktop app: React/Vite UI in `src/renderer`, Tauri v2 shell in `src-tauri` |
| `backend-rs/` | Rust engine library (`spotdl-backend`) and stdin/stdout wrapper |
| `scripts/` | Fetch yt-dlp, stage sidecars, package portable ZIP |
| `docs/protocol.md` | JSON-lines contract and the Tauri in-process bridge |
| `docs/memory.md` | RAM measurements and targets |
| `docs/screenshots/` | UI screenshots |
| `build_plan.md` | Plan and decisions |

The old Electron + Python app is archived in git tag `v1.0.0-electron` and the
previous release `V-1.0.0`; it is no longer part of the working tree.

## Sidecar licenses

- **yt-dlp** — Unlicense (public domain). Downloaded from the official
  [yt-dlp releases](https://github.com/yt-dlp/yt-dlp/releases).
- **ffmpeg** — GPL v3 for the full Windows build from
  [gyan.dev](https://www.gyan.dev/ffmpeg/builds/) used in releases (some
  builds are LGPL; check the binary you redistribute). The GPL text and notices
  ship with the app in `THIRD-PARTY-NOTICES.md` and
  `licenses/FFmpeg-GPL-3.0.txt`.

SpotifyDL's own code is licensed under the [MIT License](LICENSE).

## Metadata source and disclaimer

The Rust engine reads public Spotify metadata from the **embed player page**.
It needs no Spotify account and no API credentials. Playlist embeds contain at
most 100 tracks; longer playlists are truncated for now.

This is scraping, not the official Spotify Web API. It may break when Spotify
changes the page, and it may conflict with Spotify's terms of service. Use it
for personal use only, and support artists by buying or streaming their music
through official channels where you can.

## Credits

- [spotdl](https://github.com/spotDL/spotify-downloader) — the original engine
- [yt-dlp](https://github.com/yt-dlp/yt-dlp) — audio extraction
- [lofty](https://github.com/Serial-ATA/lofty-rs) — audio tags and cover art
- [Tauri](https://tauri.app) + [React](https://react.dev) — desktop shell and UI
- [Electron](https://www.electronjs.org) — previous shell, archived at `v1.0.0-electron`
