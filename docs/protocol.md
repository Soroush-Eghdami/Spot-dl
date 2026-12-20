# Backend protocol (v1)

The Electron app starts the backend once and talks to it over **stdin/stdout**.
The `spotdl-backend` binary is now a thin wrapper around the Rust library and
keeps that contract for Electron and headless testing. Tauri calls the library
directly instead (see [Tauri in-process bridge](#tauri-in-process-bridge)).
One JSON object per line, UTF-8, no pretty printing. Library output must never
reach stdout — stdout is protocol only.

Reference implementations: `backend-rs/` (Rust library plus wrapper) and the
archived Python backend at tag `v1.0.0-electron`.

The Rust engine reads public Spotify metadata from the **embed player page**.
It needs no credentials and no login. Playlist embeds cap at 100 tracks (verified
against `Rock Classics`, which has more); longer playlists are truncated for now.

This is scraping, not the official API. It may break when Spotify changes the
page, and it may conflict with Spotify's terms of service. Use it for personal
use and keep that disclaimer in the README.

```
Electron main ── JSON line ──▶ backend stdin
Electron main ◀─ JSON line ── backend stdout
```

## Commands (JS → backend)

| `cmd` | Fields | Reply |
|-------|--------|-------|
| `ping` | `id` | `result` with engine info |
| `resolve` | `id`, `urls: string[]`, `spotify` (ignored) | `resolved` or `error` |
| `download` | `id`, `urls: string[]`, `options`, `spotify` (ignored) | `track` events, `complete` or `error` |
| `cancel` | `id` | `result` `{ "ok": true }` |
| `shutdown` | `id` | `result` `{ "bye": true }`, then exit 0 |

Every command carries `id: string`. Replies echo the same `id`.

### `spotify` object (ignored)

Electron still sends the credentials saved in settings so the wire format stays
compatible with the Python engine. The Rust engine ignores this object and uses
public metadata instead. Never log these values.

```json
{ "clientId": "", "clientSecret": "", "useOfficialApi": false }
```

### `options` object (`download` only)

```json
{
  "outputDir": "C:\\Users\\me\\Music\\SpotifyDL",
  "format": "mp3",
  "bitrate": "320k",
  "audioProvider": "youtube-music",
  "overwrite": "skip",
  "threads": 4,
  "generateLrc": false,
  "skipAlbumArt": false,
  "output": "{artists} - {title}.{output-ext}"
}
```

- `format`: `mp3 | m4a | flac | ogg | opus | wav`
- `bitrate`: `128k | 192k | 256k | 320k` for lossy formats; ignored for `flac | wav`
- `audioProvider`: `youtube-music | youtube` both use YouTube search for now (YouTube Music specific search is a later improvement), `soundcloud` uses SoundCloud search. `bandcamp | piped` are not supported by the Rust engine yet and produce an `error` event.
- `overwrite`: `skip | force`
- `threads`: 1–16, number of tracks downloaded at once
- `output`: filename template joined with `outputDir`. Tokens: `{artists}`, `{artist}`, `{title}`, `{album}`, `{year}`, `{track-number}`, `{output-ext}`, `{ext}`. Values are sanitized and path traversal is blocked.
- `generateLrc`: accepted and ignored by the Rust engine for now (lyrics are postponed to the stretch phase)
- Spotify credentials (`clientId`, `clientSecret`, `useOfficialApi`) are ignored by the Rust engine.

## Events (backend → JS)

All events have `event`. Most also echo `id`.

### `booting`

Sent immediately on start, before imports finish.

```json
{ "event": "booting" }
```

### `ready`

Sent once after initialization, before reading commands.

```json
{
  "event": "ready",
  "engine": "rust",
  "version": "0.1.0",
  "ytdlp": null,
  "ffmpeg": { "available": true, "path": null, "version": "ffmpeg version 8.0.1..." }
}
```

`ytdlp` may be `null`. `ffmpeg.path`/`version` may be `null`. The Python engine
sends `spotdl` and `python` instead of `engine` and `version`; the UI accepts
both shapes.

### `result`

Generic successful reply for `ping` and `cancel`/`shutdown`.

```json
{ "event": "result", "id": "1", "data": { "engine": "rust", "version": "0.1.0", "ytdlp": null, "ffmpeg": { ... } } }
```

### `resolving`

Sent when a `resolve` job starts, after URL normalization.

```json
{ "event": "resolving", "id": "2", "total": 2 }
```

### `progress`

Per-link progress during `resolve`.

```json
{ "event": "progress", "id": "2", "step": 1, "total": 2, "message": "Reading playlist 1 of 2" }
```

`message` is free-form. Electron replaces it with `Reading N of M…` if absent.

### `resolved`

Success reply for `resolve`.

```json
{
  "event": "resolved",
  "id": "2",
  "songs": [SongMeta, ...],
  "collections": [Collection, ...]
}
```

### `download-start`

Sent after the output folder is created and before the first track.

```json
{ "event": "download-start", "id": "3", "total": 30, "outputDir": "C:\\...\\Music\\SpotifyDL" }
```

### `track`

Per-track state change. This is the only high-frequency event.

```json
{
  "event": "track",
  "id": "3",
  "url": "https://open.spotify.com/track/...",
  "state": "downloading",
  "progress": 42,
  "message": "Downloading",
  "speed": 1830000.0,
  "eta": 4
}
```

- `state`: `idle | queued | searching | metadata | downloading | converting | done | skipped | error | cancelled`
- `progress`: integer 0–100
- `speed`: bytes per second or `null`
- `eta`: seconds or `null`
- `message`: free-form
- `error`: string, only on `state: "error"`
- `path`: string, only on `done`/`skipped`

Progress is throttled by the backend (roughly every 120 ms per track).

### Tags and cover art (Rust)

After `converting`, the engine writes title, artist, album (when known), year,
album track number and the cover into the audio file with `lofty`. The cover is
downloaded from the URL in `SongMeta`; `skipAlbumArt: true` skips that download.
Tagging a track is best-effort for the cover (a missing image still leaves a
valid, tagged file) but a failed tag write fails that track.

Spotify's public embed payload limits what can be filled:

- standalone track links: year and cover, but no album name;
- album links: album name and track number, but no release year;
- playlist tracks: the playlist cover and no album name (the embed does not
  include per-track albums).

### `complete`

Final summary for a `download` job.

```json
{ "event": "complete", "id": "3", "total": 30, "ok": 27, "failed": 1, "skipped": 2, "cancelled": false }
```

`cancelled: true` means the user stopped early; the counts are what finished.

### `error`

Anything that stops a job or cannot be parsed.

```json
{ "event": "error", "id": "2", "message": "Paste at least one Spotify link first." }
```

Optional `detail` carries a traceback/log detail. The UI shows `message`.

### `engine-exit`

Not sent by the backend. Electron synthesizes it when the child process dies,
so the UI can show "engine stopped".

## Tauri in-process bridge

The Tauri shell (`Tauri/src-tauri`) depends on `spotdl-backend` as a library;
there is no child backend process. `Engine::resolve(id, urls, tx)` and
`Engine::download(id, urls, options, tx)` send the same `Event` variants shown
above into a bounded `tokio::sync::mpsc::channel(256)`. A forwarder task emits
each event on the Tauri event `backend:event`, and the UI's `api.ts` listens to
it. Call results are returned directly as typed values instead of `resolved`
being the only source of the result:

| Tauri command | Arguments | Returns |
|---------------|-----------|---------|
| `ping` | — | `EngineInfo` |
| `resolve` | `urls: string[]` | `ResolveResult` (`songs`, `collections`) |
| `download` | `urls: string[]`, `options` | `DownloadResult` (`total`, `ok`, `failed`, `skipped`, `cancelled`) |
| `cancel` | — | `null` |
| `get_settings` | — | `AppSettings` |
| `save_settings` | `patch: Partial<AppSettings>` | saved `AppSettings` |
| `pick_folder` | — | folder path or `null` |
| `open_path` | `target: string` | `null` |
| `open_external` | `url: string` | `null` (`http`/`https` only) |
| `read_clipboard` | — | clipboard text |
| `app_version` | — | app version string |
| `open_logs` | — | `null` (opens the app log folder) |

Notes:

- `booting` and `ready` events are only sent by the wrapper binary. The Tauri UI
  calls `ping` on mount and feeds the result into the same `ready` state.
- Failed commands reject with a plain error string; `api.ts` maps
  `ping`/`resolve`/`download`/`cancel` to the existing `ApiResult` shape.
- Settings are stored in Tauri's app-config directory (`settings.json`). The
  Spotify client secret is stripped from that file and kept in the OS keychain
  via `keyring` (service `com.soroush.spotifydl`, account
  `spotify-client-secret`).
- The Tauri capability allows `core:default` only; folder picker and opener are
  called from Rust commands, not directly from JS.

## Data shapes

### `SongMeta`

```json
{
  "url": "https://open.spotify.com/track/5IhwGCJ4lUwhc6sqsLh3kG",
  "id": "5IhwGCJ4lUwhc6sqsLh3kG",
  "title": "Still Not Here",
  "artist": "TalkinToys",
  "artists": ["TalkinToys"],
  "album": "Still Not Here",
  "duration": 198,
  "cover": "https://i.scdn.co/image/...",
  "year": 2024,
  "explicit": false,
  "trackNumber": 1,
  "listName": null,
  "listUrl": null,
  "listPosition": null,
  "listLength": null,
  "kind": "track"
}
```

- `duration`: seconds
- `cover`: URL or `null`
- `list*`: playlist/album context, often `null`
- `kind`: `track | album | playlist | artist | episode | link`

### `Collection`

```json
{
  "url": "https://open.spotify.com/playlist/...",
  "kind": "playlist",
  "name": "Today's Top Hits",
  "cover": "https://i.scdn.co/image/...",
  "count": 50,
  "error": "optional message"
}
```

A failed link still produces a collection with `count: 0` and `error`.

## Behavioral rules

1. **One job at a time.** `resolve` and `download` refuse to start if another job
   is running (`error`: "Another job is still running...").
2. **Cancel is cooperative.** It sets a flag; running child processes are
   stopped and the job sends `complete` with `cancelled: true`. Tracks that
   already finished keep their counts.
3. **Shutdown is clean.** Cancel any job, reply `result`, exit 0. Closing stdin
   also exits 0.
4. **Bad input never crashes the loop.** Invalid JSON is ignored; unknown
   commands produce an `error` event.
5. **stdout is sacred.** Only protocol lines. Everything else goes to stderr.

## Hardening (Rust)

- Embed page requests time out after 20s and retry transient failures (network
  errors, timeouts, HTTP 408/5xx, unexpected page) up to 3 attempts with
  exponential backoff (500ms, 1s). 404 and 429 fail immediately with a clear
  message.
- Cover art downloads time out after 10s and retry once on transient failures.
  They never fail a track.
- YouTube/SoundCloud search has a 60s timeout per attempt and retries transient
  failures up to 3 attempts. `yt-dlp` downloads retry once on transient errors
  (timeouts, 5xx, bot check, stalls) after clearing partial temp files. A
  download that prints nothing for 60s is killed; each attempt is capped at
  20 minutes.
- YouTube's bot-check paragraph is shortened to one line; errors are decoded
  lossily so non-UTF-8 output cannot hide the reason.
- Missing `yt-dlp` or `ffmpeg` never crashes the process. `ready`/`ping` still
  answer (`ytdlp: null` / `ffmpeg.available: false`), and `download` returns an
  `error` event naming the missing tool and how to provide it.
- Tool version probes have a 5s timeout.
- Credentials in `spotify` are dropped while parsing the command. Electron's
  `backend.log` redacts `clientId`/`clientSecret` values if a child ever echoes
  them.
- The resolved-song cache is cleared at the start of each new `resolve`, so it
  holds only the current result set.

## Rust port checklist

- [x] `ping` matches `ready`/`result` shapes
- [x] `resolve` supports track/album/playlist/artist (playlists cap at 100)
- [x] `download` emits the same `track` states and throttling
- [x] `complete` counts match Python for ok/failed/skipped/cancelled
- [x] tags and cover art are written, `skipAlbumArt` is honored
- [x] downloads run concurrently, capped by `threads`
- [x] `cancel` stops the job, kills running children, and reports `cancelled: true`
- [x] `shutdown` and EOF exit 0
- [x] malformed/unknown commands do not kill the process
- [x] network calls have timeouts and transient failures retry with backoff
- [x] missing `yt-dlp`/`ffmpeg` produce clear `error` events, not a crash
- [x] Spotify credentials are ignored and never logged
