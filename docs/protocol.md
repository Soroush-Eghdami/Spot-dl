# Backend protocol (v1)

The Electron app starts the backend once and talks to it over **stdin/stdout**.
One JSON object per line, UTF-8, no pretty printing. Library output must never
reach stdout — stdout is protocol only.

Reference implementation: `Electron/backend/spotdl_backend.py`.

```
Electron main ── JSON line ──▶ backend stdin
Electron main ◀─ JSON line ── backend stdout
```

## Commands (JS → backend)

| `cmd` | Fields | Reply |
|-------|--------|-------|
| `ping` | `id` | `result` with engine info |
| `resolve` | `id`, `urls: string[]`, `spotify` | `resolved` or `error` |
| `download` | `id`, `urls: string[]`, `options`, `spotify` | `track` events, `complete` or `error` |
| `cancel` | `id` | `result` `{ "ok": true }` |
| `shutdown` | `id` | `result` `{ "bye": true }`, then exit 0 |

Every command carries `id: string`. Replies echo the same `id`.

### `spotify` object

```json
{ "clientId": "", "clientSecret": "", "useOfficialApi": false }
```

Credentials are optional. Empty strings + `useOfficialApi: false` means the
backend falls back to its built-in free client. Never log these values.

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
- `bitrate`: `128k | 192k | 256k | 320k` (ignored for lossless formats)
- `audioProvider`: `youtube-music | youtube | soundcloud | bandcamp | piped`
- `overwrite`: `skip | force`
- `threads`: 1–16
- `output`: filename template joined with `outputDir`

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
  "spotdl": "4.6.0",
  "ytdlp": "2026.10.26",
  "python": "3.13.3",
  "ffmpeg": { "available": true, "path": "C:\\...\\ffmpeg.exe", "version": "ffmpeg version 8.0.1..." }
}
```

`ytdlp` may be `null`. `ffmpeg.path`/`version` may be `null`.

### `result`

Generic successful reply for `ping` and `cancel`/`shutdown`.

```json
{ "event": "result", "id": "1", "data": { "spotdl": "4.6.0", "ytdlp": "...", "python": "...", "ffmpeg": { ... } } }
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
2. **Cancel is cooperative.** It sets a flag; the active track finishes, then
   the job sends `complete` with `cancelled: true`.
3. **Shutdown is clean.** Cancel any job, reply `result`, exit 0. Closing stdin
   also exits 0.
4. **Bad input never crashes the loop.** Invalid JSON is ignored; unknown
   commands produce an `error` event.
5. **stdout is sacred.** Only protocol lines. Everything else goes to stderr.

## Rust port checklist

- [ ] `ping` matches `ready`/`result` shapes exactly
- [ ] `resolve` supports track/album/playlist/artist, with pagination
- [ ] `download` emits the same `track` states and throttling
- [ ] `complete` counts match Python for ok/failed/skipped/cancelled
- [ ] `cancel` stops after the current track
- [ ] `shutdown` and EOF exit 0
- [ ] malformed/unknown commands do not kill the process
