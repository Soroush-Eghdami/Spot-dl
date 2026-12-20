# SpotifyDL

A dark, warm desktop app for turning Spotify links into local audio files.

The repository holds the Rust rewrite in progress:

| Path | What it is |
|------|------------|
| `Tauri/` | Current desktop shell (Tauri v2 + the same React UI), running the Rust engine in-process |
| `backend-rs/` | Rust download engine library (`spotdl-backend`) plus a thin stdin/stdout wrapper binary |
| `Electron/` | Legacy Electron shell and the original Python/`spotdl` backend |
| `docs/protocol.md` | JSON-lines contract and the Tauri in-process bridge |
| `docs/memory.md` | RAM measurements and targets |
| `build_plan.md` | The step-by-step plan and decisions |

## Metadata source and disclaimer

The Rust engine reads public Spotify metadata from the **embed player page**.
It needs no Spotify account and no API credentials. Playlist embeds contain at
most 100 tracks; longer playlists are truncated for now.

This is scraping, not the official Spotify Web API. It may break when Spotify
changes the page, and it may conflict with Spotify's terms of service. Use it
for personal use only, and support artists by buying or streaming their music
through official channels where you can.

## Current status

- **Phase 1 (Rust backend):** implemented — resolve, match, download, tags and
  cover art, concurrency, skip, cancel, settings mapping and hardening
  (timeouts, retries, clear missing-tool errors, credential-safe logging).
- **Phase 2 (Tauri shell):** implemented — the Tauri app runs the engine
  in-process, the React UI talks to it through a thin `invoke`/`listen` wrapper,
  settings live in Tauri's app-config directory with the Spotify client secret
  in the OS keychain, and `yt-dlp`/`ffmpeg` are wired as sidecars.
- **Next (Phase 3):** installers, release cleanup, licenses/CI and memory
  checkpoints.
- The Electron app remains in `Electron/` for reference; it still runs the
  Python backend by default, or the Rust wrapper with `BACKEND=rust`.

## Rust engine settings

The UI sends the same `options` object to both backends (see
`docs/protocol.md`).

| Setting | Behaviour in the Rust engine |
|---------|------------------------------|
| `format` | `mp3`, `m4a`, `flac`, `wav`, `ogg`, `opus` via `yt-dlp --audio-format` |
| `bitrate` | `128k`, `192k`, `256k`, `320k` for lossy formats; ignored for `flac`/`wav` |
| `audioProvider` | `youtube-music` and `youtube` use YouTube search (`ytsearch`) for now; `soundcloud` uses SoundCloud search (`scsearch`). `bandcamp` and `piped` are not supported yet and return a clear error. |
| `outputDir` | Where finished files go; defaults to `~/Downloads/SpotifyDL` |
| `overwrite` | `skip` keeps existing files, `force` replaces them |
| `threads` | 1–16 tracks downloaded at once |
| `skipAlbumArt` | Skips downloading and embedding the cover image |
| `generateLrc` | **Not yet supported** in the Rust engine (postponed to stretch goals). The option is accepted and ignored. |
| `output` | Filename template with `{artists}`, `{artist}`, `{title}`, `{album}`, `{year}`, `{track-number}`, `{output-ext}`, `{ext}` |
| Spotify client credentials | Ignored by the Rust engine; no official API is used yet |

Known metadata limits come from the embed page: standalone track links have no
album name, album links have no release year, and playlist tracks use the
playlist cover with no album.

Transient network failures (timeouts, dropped connections, HTTP 5xx, YouTube's
bot check) are retried with short backoff; downloads with no output for 60
seconds are stopped. Missing `yt-dlp` or `ffmpeg` shows a clear error instead of
crashing the engine.

## Settings and secrets (Tauri)

- Settings are stored in `%APPDATA%\com.soroush.spotifydl\settings.json` on
  Windows (Tauri's app-config directory on other platforms).
- The Spotify client secret is **never written to that JSON**. It is stored in
  the OS keychain (Windows Credential Manager, macOS Keychain, Secret Service
  on Linux) under service `com.soroush.spotifydl` and account
  `spotify-client-secret`. Saving an empty secret deletes the entry. The Rust
  engine still ignores Spotify credentials; they are stored only for the UI.
- If the keychain cannot be read or written, the app keeps working with defaults
  or reports a clear save error.

## Requirements

- **Node 22+** for the React/Vite UI and Tauri CLI
- **Rust** stable toolchain
- **Windows:** WebView2 Runtime (usually preinstalled) and MSVC build tools
- **ffmpeg** and **yt-dlp** locally to prepare the bundled sidecars (see below);
  end users get them next to the packaged app
- **Python 3.12+** only if you run the legacy Python backend

## Build and run

Standalone Rust engine wrapper (useful without a UI):

```powershell
cd backend-rs
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

### Tauri app

Prepare the sidecars once (binaries are gitignored):

```powershell
pwsh scripts/fetch-ytdlp.ps1
pwsh scripts/prepare-tauri-sidecars.ps1
```

The second script copies the tools to `Tauri/src-tauri/binaries/` using the
Tauri target-triple suffix (default `*-x86_64-pc-windows-msvc.exe`). Use
`-YtDlp` / `-Ffmpeg` or `YTDLP_PATH` / `FFMPEG_PATH` to override the sources.
Tauri copies `externalBin` entries next to the dev binary, where the engine
looks first.

Run and check the app:

```powershell
cd Tauri
npm install
npm run tauri dev
```

```powershell
cd Tauri
npm run typecheck
npm run build

cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo test keychain_roundtrip -- --ignored
```

The keychain test writes and deletes a temporary entry in the real OS keychain.
A release build is `npm run tauri build`.

### Sidecar licenses

Check before redistributing:

- **yt-dlp** is released under the **Unlicense** (public domain). The fetch
  script downloads it from the official `yt-dlp/yt-dlp` releases.
- **ffmpeg** builds are commonly **GPL** or **LGPL** depending on how they were
  compiled (for example, the gyan.dev "full" build used locally is GPL). Bundle
  the matching license text and source/offer as required, or use an LGPL build.

`Tauri/src-tauri/tauri.conf.json` lists `binaries/yt-dlp` and `binaries/ffmpeg`
under `bundle.externalBin`.

## Legacy Electron build

```powershell
cd Electron
npm install
$env:BACKEND = "rust"   # optional; omit to use the Python backend
npm start
```

The Electron app logs backend traffic to
`%APPDATA%/spotify-dl/logs/backend.log`.

## Credits

- [spotdl](https://github.com/spotDL/spotify-downloader) — the original engine
- [yt-dlp](https://github.com/yt-dlp/yt-dlp) — audio extraction
- [lofty](https://github.com/Serial-ATA/lofty-rs) — audio tags and cover art
- [Tauri](https://tauri.app) + [React](https://react.dev) — current desktop shell and UI
- [Electron](https://www.electronjs.org) — previous desktop shell
