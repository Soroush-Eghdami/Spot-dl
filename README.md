# SpotifyDL

A dark, warm desktop app for turning Spotify links into local audio files.

The repository holds two generations of the app while the rewrite is in progress:

| Path | What it is |
|------|------------|
| `backend-rs/` | Rust download engine (`spotdl-backend`), the new backend |
| `Electron/` | The current desktop shell and the old Python/`spotdl` backend |
| `docs/protocol.md` | JSON-lines contract between the UI and the backend |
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
  Live RAM checkpoints and the switch to daily use are the remaining Phase 1
  wrap-up.
- **Electron shell:** runs the Python backend by default; set `BACKEND=rust` to
  use `backend-rs/target/debug/spotdl-backend.exe`.
- **Phase 2 (Tauri):** next.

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

## Requirements

- **Node 22+** for the Electron/React UI
- **ffmpeg** on `PATH`, or set `FFMPEG_PATH`
- **yt-dlp** (`backend-rs/vendor/yt-dlp.exe` for dev, or set `YTDLP_PATH`)
- Rust toolchain (stable) to build `backend-rs`
- Python 3.12+ only if you still run the old Python backend

Fetch the dev `yt-dlp` sidecar:

```powershell
pwsh scripts/fetch-ytdlp.ps1
```

## Build and run

Rust engine:

```powershell
cd backend-rs
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

Electron UI with the Rust engine:

```powershell
cd Electron
npm install
$env:BACKEND = "rust"
npm start
```

The Electron app logs backend traffic to
`%APPDATA%/spotify-dl/logs/backend.log`.

## Credits

- [spotdl](https://github.com/spotDL/spotify-downloader) — the original engine
- [yt-dlp](https://github.com/yt-dlp/yt-dlp) — audio extraction
- [lofty](https://github.com/Serial-ATA/lofty-rs) — audio tags and cover art
- [Electron](https://www.electronjs.org) + [React](https://react.dev) — current UI
