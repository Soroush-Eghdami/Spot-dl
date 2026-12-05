# Memory baseline

Why: the Rust rewrite exists partly to cut RAM. We can't claim a win without
numbers. Measure the same three situations before and after each phase.

## How to measure

1. Start the app.
2. Wait until the engine chip says **Engine ready** and the UI is idle.
3. Open Task Manager → **Details**, or run PowerShell:

```powershell
Get-Process SpotifyDL,spotdl-backend |
  Select-Object ProcessName, Id, @{n='WS_MB';e={[math]::Round($_.WorkingSet64/1MB,1)}}
```

4. Sum **all** related processes: Electron main, renderer, GPU, utility
   processes, the backend, plus `yt-dlp` and `ffmpeg` if running.
5. Record working set (MB), not private bytes.

## Test machine

- Windows (win32 x64)
- Electron build: `SpotifyDL 1.0.0` (Electron 44, packaged `win-unpacked`)
- Python backend: `spotdl 4.6.0`, `yt-dlp 2026.10.26`, Python 3.13
- Measured: 2026-12-05

## Electron baseline

### 1. Idle (app open, nothing resolved)

| Process | Working set |
|---------|-------------|
| SpotifyDL (main) | 172.6 MB |
| SpotifyDL (renderer) | 103.5 MB |
| SpotifyDL (GPU) | 103.6 MB |
| SpotifyDL (utility) | 43.6 MB |
| spotdl-backend | 201.5 MB |
| **Total** | **624.8 MB** |

### 2. Big playlist resolved (100+ tracks)

| Process | Working set |
|---------|-------------|
| Electron + backend | _pending manual measurement_ |
| **Total** | _pending_ |

Steps: resolve a playlist with at least 100 tracks, wait for the queue to
render, then measure.

### 3. Downloading with 4 threads

| Process | Working set |
|---------|-------------|
| Electron + backend | _pending manual measurement_ |
| yt-dlp (×4) | _pending_ |
| ffmpeg | _pending_ |
| **Total** | _pending_ |

Steps: start a 20+ track download with `threads = 4`, measure while at least
two tracks are downloading.

## Rust checkpoints

| After | Situation | Total |
|-------|-----------|-------|
| Phase 1 (Rust backend in Electron) | idle | — |
| Phase 1 | 100+ resolved | — |
| Phase 1 | 4-thread download | — |
| Phase 2 (Tauri) | idle | — |
| Phase 2 | 100+ resolved | — |
| Phase 2 | 4-thread download | — |

## Rules that actually move the number

- Stream audio to disk; never hold whole files or covers in memory.
- Bounded channels (`mpsc::channel(N)`), not unbounded queues.
- Cap concurrency: each download is a `yt-dlp` process, and `yt-dlp` is Python.
- Drop per-track metadata, cover bytes and buffers as soon as the track ends.
- Avoid `.clone()` of large payloads; pass references or `Arc`.
- Kill child processes on cancel and exit — orphan `yt-dlp`/`ffmpeg` eat RAM.
- UI: virtualize long lists, small thumbnails, throttle progress re-renders.

If a number looks bad, find *which process* is responsible before optimizing.
