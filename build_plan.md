# SpotifyDL → Rust: Build Plan

> Goal: replace the Python (`spotdl`) backend with a Rust backend, then replace Electron with Tauri, and end up with one small Rust-powered desktop app.
> Mode: **mentor mode**. Claude gives skeletons and explains concepts. **You write the code.** Claude reviews it and explains bugs.

---

## 0. The big picture

```
TODAY                                  TARGET
React UI                               React UI (unchanged)
  │ (Electron IPC)                       │ (Tauri commands + events)
Electron main (Node)                   Tauri core (Rust)
  │ (JSON lines over stdin/stdout)       │ (function calls / channels)
Python backend (spotdl, PyInstaller)   Rust "engine" module
  │                                      │
yt-dlp + ffmpeg                        yt-dlp + ffmpeg (sidecar binaries)
```

### Why this order?

Your **JSON-lines protocol is a contract** between UI and backend. If a new backend speaks the same protocol, the UI can't tell the difference. That means we can:

1. Swap the backend first (Phase 1) while Electron keeps working.
2. Swap the shell second (Phase 2) once the engine is trusted.

Doing both at once would mean two moving parts and no way to tell which one is broken. One change at a time.

### What we are NOT rewriting

`yt-dlp` and `ffmpeg` stay as external tools (sidecars). Rewriting a YouTube extractor in Rust is a years-long job and breaks every time YouTube changes. We write the *orchestration*: resolve, match, download, tag, report progress.

### Known trade-offs (decide knowingly)

- **Free Spotify client mode goes away.** It relied on scraping via `spotapi`. The Rust version will use the official API with the user's own credentials. (Decision point in Phase 1.5.)
- **Matching quality.** `spotdl` has years of tuning in how it picks the right YouTube Music result. Ours will start simpler and improve.
- **Keep the Python backend working** until the Rust one reaches parity. It is your safety net and your reference implementation.

> Reminder for the README: personal-use disclaimer. Downloading audio matched from Spotify metadata may conflict with Spotify's ToS / copyright law depending on use.

---

## Working agreement (how we do each step)

For every step below:

1. **Read** the "Concepts" list. Skim the linked chapter or doc first.
2. **Try** the task yourself. Get stuck? That's fine, that's the learning.
3. **Show Claude** your code and the compiler errors. Ask "why".
4. **Done when** the checkpoint passes, then commit with a clear message.

Rules for yourself:
- Don't copy-paste solutions you don't understand. Ask for the reasoning.
- Read compiler errors fully. Rust's errors are teachers.
- Small commits. One step = one or two commits.
- Resist `.unwrap()` everywhere. Use it in throwaway experiments only, then replace it with proper error handling.

---

## Phase 0: Preparation (about 1 to 2 days)

### 0.1 Install the toolchain
- Install Rust via `rustup`. Verify `rustc --version` and `cargo --version`.
- Editor: install `rust-analyzer` (VS Code extension or your Neovim LSP).
- Run `cargo fmt` and `cargo clippy` regularly. Clippy is a free tutor.

### 0.2 Learn the minimum before writing real code
Read in *The Rust Book*: ownership, borrowing, structs, enums, `match`, `Option`/`Result`, error handling, modules.
Do not try to learn everything. You will learn async, traits and lifetimes when you meet them.

### 0.3 Document the existing protocol (very important)
Open your Python backend and write `docs/protocol.md` with **every** message shape, both directions:
- Commands: `ping`, `resolve`, `download`, `cancel`, `shutdown`: exact fields and types.
- Events: `result`, `resolved`, `track`, `complete`, and errors: exact fields and types.
- What `options` and `spotify` objects contain.
- How errors are reported.

**Why:** the Rust backend must match this exactly. Writing it down now means you're implementing from a spec instead of guessing, and it forces you to understand your own system.

### 0.4 Repo layout
Create a new folder; do not touch `backend/` yet:

```
Spot-dl-electron/
├── backend/          # existing Python (keep for now)
├── backend-rs/       # NEW: Rust crate
├── docs/protocol.md
└── ...
```

Create the crate: `cargo new backend-rs`.
Work on a branch: `git switch -c rust-backend`.

### 0.5 Measure the Electron baseline
Before changing anything, record how much RAM the current app uses, so every later number has something to compare against.
- Task Manager → **Details** tab. Add up *all* processes: Electron (main, renderer, GPU), the Python backend, `yt-dlp`, `ffmpeg`.
- Measure 3 situations: **idle**, **playlist resolved (100+ tracks)**, **downloading with 4 threads**.
- Write the numbers in `docs/memory.md`.

**Done when:** toolchain works, `protocol.md` exists, baseline numbers are written, `cargo run` prints "Hello".

---

## Phase 1: Rust backend that speaks the same protocol

### 1.1 Ping over stdin/stdout
**Goal:** read one line from stdin, parse JSON, answer `ping` on stdout.

**Concepts:** `std::io::stdin`, `BufRead::lines`, `println!`/`flush`, `serde_json::Value`.

**Task:** loop over stdin lines. For `{"id":"1","cmd":"ping"}` print `{"event":"result","id":"1","data":{...}}` (match your Python output exactly).

**Why start untyped:** you see the raw problem before the abstraction, so the next step feels earned.

**Done when:** `echo '{"id":"1","cmd":"ping"}' | cargo run` prints the right line.

### 1.2 Typed protocol with serde
**Goal:** replace `Value` with real types.

**Concepts:** `#[derive(Serialize, Deserialize)]`, enums with data, `#[serde(tag = "cmd", rename_all = "lowercase")]`, `Option<T>`, `Result`.

**Task:** model `Command` (enum) and `Event` (enum). Invalid JSON should produce an error *event*, not a crash.

**Why enums:** the compiler forces you to handle every command. Add a new one later and every `match` that forgot it fails to compile.

**Done when:** all 5 commands parse; garbage input produces an error event and the loop continues.

### 1.3 Async main loop and clean shutdown
**Goal:** a loop that can read commands while work is running in the background.

**Concepts:** `tokio` (`#[tokio::main]`, `spawn`), `tokio::io::BufReader`, `mpsc` channels, graceful shutdown.

**Task:**
- One task reads stdin and dispatches commands.
- One task owns stdout and writes events from a channel. **Only one writer to stdout**, otherwise lines interleave and corrupt the protocol.
- `shutdown` exits cleanly.

**Why channels:** many download tasks will report progress at once; a single writer task keeps output sane.

**Done when:** `ping` still works, `shutdown` exits with code 0, and stdin closing also exits cleanly (Electron died, so don't become a zombie).

### 1.4 Plug it into Electron (the first big win)
**Goal:** Electron launches your Rust exe instead of the Python one.

**Task:**
- Find where Electron spawns `spotdl-backend.exe`. Add a setting or env var, e.g. `BACKEND=rust`, to choose the binary.
- Point it at `backend-rs/target/debug/…`.

**Done when:** the app starts using the Rust backend and `ping` works from the real UI. Resolve and download will fail, and that's expected.

### 1.5 `resolve`: Spotify metadata
**Goal:** turn Spotify URLs into a list of tracks (title, artists, album, duration, cover URL).

**Concepts:** `reqwest`, `rspotify` (or raw HTTP to the Spotify Web API), OAuth *client credentials* flow, pagination, URL parsing (`url` crate or a regex), `thiserror`/`anyhow`.

**Task:**
- Parse the URL type (track / album / playlist / artist) and ID.
- Fetch metadata using credentials from the command's `spotify` field.
- Return the `resolved` event in the shape from `protocol.md`.
- Handle playlists with more than 100 tracks (pagination).

**⚠️ Verify before building:** Spotify has changed which endpoints and permissions are available to developer apps over time. Check the **current** Web API docs for the exact endpoints and limits on playlists/artists before you commit to a design. Don't trust any plan (including this one) over the live docs.

**Decision point:** what to do about "free client, no credentials" mode?
- (a) Drop it. Require credentials. (Simplest, most honest.)
- (b) Keep Python only for that mode. (Defeats the purpose.)
- Pick (a) unless you have a strong reason.

> **Decision (recorded during 1.5):** use one credential-free path for all link
> types by reading the public embed page, behind a `MetadataProvider` trait. The
> live API now requires user OAuth for playlist items, so client credentials no
> longer cover public playlists. Trade-off: the embed parser is brittle and
> playlists cap at 100 tracks. An official-API provider can be added later as a
> second trait implementation without touching the engine.

**Done when:** pasting a track, album and playlist URL in the UI shows correct track lists.

### 1.6 Matching: find the audio source
**Goal:** for each Spotify track, pick the best YouTube (Music) result.

**Concepts:** spawning processes (`tokio::process::Command`), parsing JSON output from `yt-dlp --dump-json`, string normalization, scoring.

**Task:**
- Query via `yt-dlp "ytsearch5:<artist> <title>"` (start here; YouTube Music specific search comes later).
- Score each candidate: duration difference (strongest signal), title/artist word overlap, penalize "live", "cover", "remix" unless the Spotify title has them.
- Pick the best; if the score is too low, report "no match".

**Why a scoring function:** it's pure logic with no I/O, which makes it perfect for Rust unit tests (`#[test]`). Write tests with real examples of tricky titles.

**Done when:** 20 songs you know resolve to the right video at least 90% of the time. Keep a small table of failures to improve later.

> **Implemented:** `backend-rs/src/matcher.rs` scores candidates (duration first,
> then title words, artist, junk-word penalties) and `source.rs` runs
> `yt-dlp --dump-json "ytsearch5:..."`. The sidecar is found via `YTDLP_PATH`,
> next to the exe, `backend-rs/vendor/`, or `PATH`; `scripts/fetch-ytdlp.ps1`
> downloads it for dev. Verified on the first 8 tracks of *All Out 80s*: 8/8
> matched, every duration within 3 seconds. The matcher stays internal until
> `download` uses it in 1.7.

### 1.7 `download` v1: one track end to end
**Goal:** download one matched track as an mp3.

**Concepts:** child processes, streaming stdout line by line, `yt-dlp` flags (`-x`, `--audio-format`, `--audio-quality`, `--newline`, `--progress-template`), file paths (`PathBuf`), sanitizing filenames.

**Task:**
- Run yt-dlp with output to a temp path, using `ffmpeg` on PATH for conversion.
- Parse progress lines → emit `track` events (percent, speed, ETA) with the same shape as the Python backend.
- Move the finished file to `outputDir` using the `output` template (`{artists} - {title}.{output-ext}`).

**Done when:** a single track downloads from the UI, with a live progress bar.

> **Implemented:** `download` gathers each requested song from the job cache
> (re-reading the embed page if a URL is missing), matches it, then runs
> `yt-dlp -x` with a progress template. Progress is throttled to 120 ms, and
> `ffmpeg` comes from `FFMPEG_PATH`, next to the exe, or `PATH`. The `output`
> template is rendered with each value sanitized *before* substitution, so a
> slash in a title cannot create folders. Verified end to end with one track and
> a 3-track slice of *All Out 80s*: 3/3 downloaded as valid 128 kbps mp3s.
> `skip` and `force` already work; concurrency and full cancel come in 1.9.

### 1.8 Tags and album art
**Goal:** the mp3 has correct title/artist/album/cover.

**Concepts:** the `lofty` crate, downloading an image (`reqwest`), error handling when art is missing, honoring the `skipAlbumArt` setting.

**Done when:** the file shows full metadata and cover art in your music player.

> **Implemented:** tags are written with `lofty` right after conversion, before
> the file is moved into place. Title, artist, year and cover come from the
> embed payload; album and track number are filled for album links only. The
> public embed page has no album name for standalone track links and no release
> year for albums, so those fields stay empty there (see `docs/protocol.md`).
> `skipAlbumArt` skips the cover download. Verified with ffprobe: a track link
> got title/artist/date plus a 640×640 cover; an album track got album and
> track number; `skipAlbumArt` left an audio-only file.

### 1.9 Playlists, concurrency, skip, cancel
**Goal:** feature parity with the settings table.

**Concepts:** `tokio::sync::Semaphore` (limit to `threads`), `JoinSet`, `CancellationToken` (`tokio-util`) or killing the child process, `Path::exists`.

> **Implemented:** downloads run in a `JoinSet` with a `Semaphore` capped by
> `threads` (1–16). Verified with 4 tracks at `threads=4`: two finished and two
> hit a YouTube search timeout; re-running with `skip` skipped the two existing
> files and downloaded the other two. Cancel was verified with 6 tracks at
> `threads=2`: after the first `done`, `cancel` produced `complete` with
> `cancelled: true` and one `ok`, and no `yt-dlp`/`ffmpeg` processes were left.
> Search also stops early on cancel. Reliability fixes along the way: `yt-dlp`
> children get `kill_on_drop`, the cancel timer is no longer recreated inside
> `select!`, and engine info is computed once so `ping` cannot block the command
> loop.

**Task:**
- Download many tracks concurrently, capped by `threads`.
- `overwrite = skip` skips existing files.
- `cancel` stops after the current track (match the Python behavior from `protocol.md`).
- Send a final `complete` event with a summary (done / skipped / failed).

**Done when:** a 30-track playlist downloads with 4 threads, can be cancelled mid-way, and re-running it skips everything.

### 1.10 Settings, formats, bitrate, lyrics
**Goal:** every row in your settings table works or is consciously dropped.

**Task:** map `format`, `bitrate`, `audioProvider`, `generateLrc`, etc. For lyrics (`.lrc`), it's fine to postpone to the stretch phase. Note it in the README as "not yet".

> **Implemented:** `format` maps to `yt-dlp --audio-format`; `bitrate` now applies to
> every lossy format (verified m4a at 192k → 196 kbps) and is skipped for
> `flac`/`wav`. `audioProvider` maps `youtube-music`/`youtube` to `ytsearch` and
> `soundcloud` to `scsearch` (verified a SoundCloud download); `bandcamp`/`piped`
> are consciously dropped and return a clear error. `threads`, `overwrite`,
> `skipAlbumArt`, `outputDir` and the filename template already work from 1.7–1.9.
> `generateLrc` is accepted and consciously postponed (documented in the root
> README). Spotify credentials stay ignored as decided in 1.5.

### 1.11 Hardening
- Timeouts on every network call.
- Retry with backoff on transient failures.
- Missing `yt-dlp`/`ffmpeg`: a clear error event, not a crash.
- Never log secrets (client ID/secret).
- `cargo clippy` clean, `cargo test` passes.

> **Implemented:** new `retry` module with 500ms/1s/2s backoff and transient
> classification. Embed fetches retry 3 times on network/5xx failures (404/429
> fail immediately); covers retry once with a 10s timeout; search retries up to
> 3 times; downloads retry once after clearing partial temp files and are killed
> after 60s with no output (20 min cap per attempt). Tool version probes have a
> 5s timeout, so a missing or hung sidecar still produces `ready` and a clear
> `error` event on download. Fixed a real bug found during verification: `yt-dlp`
> stderr was read with `read_to_string`, so a non-UTF-8 byte emptied the error
> and hid the reason; it now decodes lossily and shortens YouTube's bot-check
> wall of text to one line. Electron redacts `clientId`/`clientSecret` in
> `backend.log`, and the song cache clears on each new resolve so it stays
> bounded. Verified live: missing `ffmpeg`/`yt-dlp` return clear errors and exit
> 0; bot-check errors are classified as transient and shortened to one line,
> and non-UTF-8 output no longer hides the reason; tagged mp3 with 640×640 cover
> still works; cancel left no `yt-dlp`/`ffmpeg` processes. `cargo test` 34
> passed (2 live tests ignored), `cargo clippy --all-targets -D warnings` clean,
> Electron typecheck/build pass.

**Phase 1 done when:** you can use the app daily with the Rust backend and you stop opening the Python one. 🎉

---

## Phase 2: Electron → Tauri

> Only start this when Phase 1 is stable.

### 2.1 Learn Tauri's model
Read the Tauri docs on: project structure, **commands** (JS → Rust calls), **events** (Rust → JS), and capabilities/permissions.

### 2.2 Scaffold
Create a Tauri v2 project (separate branch or folder). Bring over your React/Vite frontend untouched.

### 2.3 Move the engine in-process
- Turn `backend-rs` into a **library crate** (`lib.rs`) that Tauri depends on.
- Replace the stdin/stdout loop with a function API: `resolve(urls, creds)` and `download(urls, opts)`, with progress sent over a channel.
- Tauri commands call the library; progress is forwarded as Tauri events.

**Why:** the JSON-lines protocol was only needed because Electron and Python were separate processes. In one Rust process, you call functions directly. Simpler, faster, type-checked.

> Tip: keep the stdin/stdout binary as a thin wrapper around the library for a while. It's handy for testing without any UI.

### 2.4 Replace the Electron-specific bits in the frontend
Find every `window.electron…`/`ipcRenderer` call in `src/`. Replace with `invoke(...)` and `listen(...)` from Tauri. A thin `api.ts` wrapper means the rest of the UI doesn't care.

### 2.5 Settings and storage
Move settings to Tauri's app-config dir. Store the Spotify client secret using the OS keychain (e.g. the `keyring` crate) instead of plain JSON.

### 2.6 Sidecars
Bundle `yt-dlp` (and `ffmpeg`) as Tauri **sidecar** binaries so users don't install anything. Check each tool's license before redistributing.

> **Implemented:** the Tauri v2 app lives in `Tauri/` (`Tauri/src/renderer` is
> the copied React UI; `Tauri/src-tauri` is the Rust shell). `backend-rs` is
> now a library (`spotdl_backend`) exposing `Engine::resolve`/`download` with
> events over a bounded `mpsc` channel; `backend-rs/src/main.rs` is a thin
> stdin/stdout wrapper around it. Tauri commands forward engine events on
> `backend:event` and return typed results; `api.ts` wraps `invoke`/`listen` and
> attaches to `window.api`, so the UI is unchanged. Settings live in
> `%APPDATA%\com.soroush.spotifydl\settings.json`; the Spotify client secret is
> stripped from JSON and stored with `keyring` in the OS keychain (temporary
> keychain round-trip test passed). `yt-dlp` and `ffmpeg` are configured as
> Tauri `externalBin` sidecars; `scripts/prepare-tauri-sidecars.ps1` stages the
> target-suffixed binaries (gitignored). ffmpeg's GPL/LGPL build license is
> noted in the README for redistribution. Verified live in the debug app:
> `ping` reports sidecar tools from beside the app exe, the React UI resolves a
> Spotify track (1 track, Blinding Lights) with `resolving`/`progress`/`resolved`
> events, settings save sanitizes invalid values and strips the secret from
> JSON while the secret round-trips through the keychain, clipboard reading
> works, and a download flows through `download-start`/`track`/`complete`;
> YouTube's bot check and a DRM-protected SoundCloud result surfaced cleanly in
> the UI as failed tracks (the engine retries network failures). Tauri
> typecheck/build, `cargo fmt --check`, `cargo clippy --all-targets -D warnings`
> and tests pass.

**Phase 2 done when:** the Tauri app does everything the Electron one did.

---

## Phase 3: Packaging, cleanup, release

- Build the Windows installer and portable `.exe` with Tauri's bundler; compare sizes with the Electron versions (nice README stat!).
- Delete `backend/` (Python) and Electron config. Archive the old version in a tag, e.g. `v1.0.0-electron`.
- Update the README: new architecture diagram, requirements, build steps, disclaimer, and a short "Why I rewrote it in Rust" section.
- Add a LICENSE, repo description and topics.
- GitHub Actions: `cargo fmt --check`, `cargo clippy`, `cargo test`, and a release build.
- Upload release assets and check the download link works.

> **Implemented:** Tauri 2.0.0 release builds verified locally and published from
> tag `v2.0.0`: GitHub release assets are 111.7 MB portable ZIP (app exe
> 6.0 MB + `yt-dlp.exe` + `ffmpeg.exe` + licenses), 85.6 MB NSIS setup and
> 111.7 MB MSI (local build with ffmpeg 8.0.1 was 102.0 / 77.3 / 102.0 MB);
> Electron 1.0.0 was 153.1 MB setup, 139.8 MB portable and 472.8 MB unpacked.
> The portable build was extracted and smoke tested: `ping` reports engine
> 2.0.0 and finds both sidecars next to `SpotifyDL.exe`; Tauri idle was
> 459.5 MB including WebView2 (recorded in `docs/memory.md`). Added MIT
> `LICENSE`, `THIRD-PARTY-NOTICES.md` (yt-dlp Unlicense, ffmpeg GPLv3 with
> full text), bundle resources/license metadata, version bump to 2.0.0,
> `scripts/package-portable.ps1`, CI workflow for engine + desktop checks, and
> a tag-triggered release workflow that builds and publishes the Windows
> assets. Archived the Electron + Python version at tag `v1.0.0-electron`,
> cleaned generated Electron artifacts, removed the folder from git tracking
> (now gitignored locally), removed unused mobile/store icon files and the
> leftover `attention.md`. Updated README with architecture, build steps, size
> comparison, "Why I rewrote it in Rust", license notes, repo description and
> topics. Fixed the output-path unit tests to be platform-neutral so the engine
> checks pass on Linux CI too.

---

## Phase 4: Stretch goals (only when you want more)

- Synced lyrics (`.lrc`).
- Better matching: YouTube Music specific search, album-level consistency checks.
- Smarter retries and a persistent download queue (SQLite via `rusqlite`/`sqlx`).
- Auto-update `yt-dlp` sidecar.
- macOS/Linux builds.

---

## Memory budget (low RAM is a goal of this rewrite)

**Why it matters:** the Electron version uses about 1 GB. Part of this rewrite's purpose is to bring that way down. We don't promise a number up front. We **measure**, using the same 3 situations as step 0.5 (idle, big playlist resolved, downloading), and record the results in `docs/memory.md` after each phase.

### Rules for the Rust engine
- **Stream, never buffer.** Audio goes from `yt-dlp` to disk. Never load whole files into memory. Read process output line by line.
- **Bounded channels.** Use `mpsc::channel(N)` with a limit, not unbounded ones, so a slow UI can't make a queue grow forever.
- **Cap concurrency.** Each parallel download is a separate `yt-dlp` process, and `yt-dlp.exe` is Python under the hood, so it costs real memory. Default `threads` to 2 or 3, then tune from measurements.
- **Don't hold what you don't need.** After a track finishes, drop its metadata, cover image bytes and buffers. Keep only a small summary for the UI.
- **Avoid needless `.clone()` of big data.** Pass references or `Arc` instead. (Good thing to review together.)
- **Process hygiene.** Always wait on or kill child processes on cancel and on exit, so no orphan `yt-dlp`/`ffmpeg` processes keep eating RAM.

### Rules for the UI (these apply in Electron *and* Tauri)
- **Virtualize long lists** (`react-window` or similar). A 500-track playlist should render about 20 rows, not 500.
- **Small thumbnails only.** Request or downscale cover art to the size shown. Don't keep full-size images in state.
- **Throttle progress updates.** Batch them (for example 5 to 10 updates per second total), so React doesn't re-render on every byte.
- **Keep state small.** Store IDs and progress numbers, not whole track objects, wherever possible. Clean up listeners and timers on unmount.

### Release build settings (smaller binary, a bit less overhead)
In `Cargo.toml`:
```toml
[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
panic = "abort"
```
(These mainly shrink the binary. RAM wins come from the rules above, so don't expect miracles from flags.)

### Checkpoints
- [ ] After Phase 1: Rust backend alone vs Python backend alone, same 3 situations.
- [ ] After Phase 2: whole app vs the Electron baseline.
- [ ] If a number looks bad, find *which process* it is before optimizing anything.

---

## Crate cheat sheet

| Need | Crate |
|------|-------|
| Async runtime | `tokio` |
| JSON | `serde`, `serde_json` |
| HTTP | `reqwest` |
| Spotify API | `rspotify` (or raw `reqwest`) |
| Errors | `thiserror` (libs), `anyhow` (apps) |
| Audio tags | `lofty` |
| Cancellation | `tokio-util` |
| Logging | `tracing`, `tracing-subscriber` |
| Keychain | `keyring` |
| Desktop shell | `tauri` |

(Check current versions on crates.io when you add them.)

---

## Progress tracker

- [x] 0.1 Toolchain
- [ ] 0.2 Rust Book basics
- [x] 0.3 `docs/protocol.md`
- [x] 0.4 Repo layout and branch
- [ ] 0.5 Electron RAM baseline in `docs/memory.md`
- [x] 1.1 Ping
- [x] 1.2 Typed protocol
- [x] 1.3 Async loop and shutdown
- [x] 1.4 Electron uses Rust backend
- [x] 1.5 Resolve
- [x] 1.6 Matching
- [x] 1.7 Download v1
- [x] 1.8 Tags and art
- [x] 1.9 Concurrency, skip, cancel
- [x] 1.10 Settings mapping
- [x] 1.11 Hardening
- [x] 2.x Tauri migration
- [x] 3.x Packaging and release

---

## Where to start

**Step 0.3, then 1.1.** When you finish 0.3, paste your `protocol.md` here, and we'll start 1.1 together.