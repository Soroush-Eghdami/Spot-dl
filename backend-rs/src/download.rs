//! Download v1: match a track on YouTube, run `yt-dlp`, move the file home.
//!
//! One track at a time for now. Concurrency, skip rules and hard cancellation
//! arrive in 1.9.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;

use crate::matcher::{Candidate, best_match};
use crate::metadata::{EmbedProvider, MetadataProvider, parse_link};
use crate::protocol::{DownloadOptions, Event, SongMeta, TrackState, error_event};
use crate::retry;
use crate::source::{SearchSource, YtDlp};
use crate::tags;
use crate::tools;

/// Songs resolved earlier, keyed by their canonical Spotify URL.
pub type SongCache = Arc<Mutex<HashMap<String, SongMeta>>>;

/// The prefix is consumed by yt-dlp; "DL " marks a download progress line.
const PROGRESS_TEMPLATE: &str = "download:DL %(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.speed)s|%(progress.eta)s|%(progress._percent_str)s";

const EMIT_EVERY: Duration = Duration::from_millis(120);
const MAX_SEGMENT: usize = 150;

const AUDIO_EXTENSIONS: &[&str] = &["mp3", "m4a", "flac", "ogg", "opus", "wav"];

/// Keep a runaway cover from eating memory; real Spotify art is well under 1 MB.
const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;
const COVER_ATTEMPTS: usize = 2;
const COVER_TIMEOUT: Duration = Duration::from_secs(10);

/// A track that prints nothing for this long is stuck (network stall, hung
/// child); kill it and let the normal retry decide what to do.
const DOWNLOAD_STALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Hard cap per track attempt so a slow trickle cannot hang a job forever.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(20 * 60);

pub async fn run(
    tx: mpsc::Sender<Event>,
    id: String,
    raw_urls: Vec<String>,
    options: DownloadOptions,
    cache: SongCache,
    cancel: Arc<AtomicBool>,
) {
    cancel.store(false, Ordering::SeqCst);

    let mut requested = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_urls {
        let url = raw.trim().to_owned();
        if !url.is_empty() && seen.insert(url.clone()) {
            requested.push(url);
        }
    }

    if requested.is_empty() {
        crate::send(
            &tx,
            error_event(Some(id), "No tracks to download. Resolve your links again."),
        )
        .await;
        return;
    }

    let source = match SearchSource::parse(&options.audio_provider) {
        Ok(source) => source,
        Err(message) => {
            crate::send(&tx, error_event(Some(id), message)).await;
            return;
        }
    };

    let provider = EmbedProvider::new().ok();
    // Reuse the metadata client for covers; cloning a reqwest client is cheap.
    let http = provider.as_ref().map(|provider| provider.client().clone());
    let songs = match gather_songs(&requested, &cache, provider.as_ref()).await {
        Ok(songs) => songs,
        Err(message) => {
            crate::send(&tx, error_event(Some(id), message)).await;
            return;
        }
    };

    if songs.is_empty() {
        crate::send(
            &tx,
            error_event(Some(id), "No tracks to download. Resolve your links again."),
        )
        .await;
        return;
    }

    let output_dir = output_dir(&options);
    if let Err(error) = std::fs::create_dir_all(&output_dir) {
        crate::send(
            &tx,
            error_event(Some(id), format!("Cannot create output folder: {error}")),
        )
        .await;
        return;
    }

    let Some(ffmpeg) = tools::locate_ffmpeg() else {
        crate::send(
            &tx,
            error_event(
                Some(id),
                "ffmpeg was not found. Install it, put it next to the app, or set FFMPEG_PATH, then try again.",
            ),
        )
        .await;
        return;
    };

    let ytdlp = match YtDlp::locate() {
        Ok(ytdlp) => ytdlp,
        Err(message) => {
            crate::send(&tx, error_event(Some(id), message)).await;
            return;
        }
    };

    let format = audio_format(&options);
    let job_temp = std::env::temp_dir()
        .join("spotify-dl")
        .join(sanitize_segment(&id));
    if let Err(error) = std::fs::create_dir_all(&job_temp) {
        crate::send(
            &tx,
            error_event(Some(id), format!("Cannot create a temp folder: {error}")),
        )
        .await;
        return;
    }

    crate::send(
        &tx,
        Event::DownloadStart {
            id: id.clone(),
            total: songs.len(),
            output_dir: output_dir.display().to_string(),
        },
    )
    .await;

    // `download_one` needs an owned format because `options` moves into tasks.
    let format = format.to_owned();
    let options = Arc::new(options);
    let threads = options.threads.clamp(1, 16);
    let semaphore = Arc::new(Semaphore::new(threads));
    let mut jobs: JoinSet<Outcome> = JoinSet::new();

    for (index, song) in songs.iter().cloned().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }

        let tx = tx.clone();
        let id = id.clone();
        let ytdlp = ytdlp.clone();
        let ffmpeg = ffmpeg.clone();
        let temp_dir = job_temp.clone();
        let output_dir = output_dir.clone();
        let format = format.clone();
        let options = Arc::clone(&options);
        let semaphore = Arc::clone(&semaphore);
        let cancel = Arc::clone(&cancel);
        let http = http.clone();
        let total = songs.len();

        jobs.spawn(async move {
            // Wait for a free worker slot. A permit is released when this task
            // finishes, so at most `threads` tracks are active at once.
            let Ok(_permit) = semaphore.acquire_owned().await else {
                return Outcome::Cancelled;
            };
            if cancel.load(Ordering::SeqCst) {
                return Outcome::Cancelled;
            }

            download_track(
                &tx,
                &id,
                &song,
                &ytdlp,
                &ffmpeg,
                &output_dir,
                &temp_dir,
                &format,
                &options,
                source,
                http.as_ref(),
                index + 1,
                total,
                &cancel,
            )
            .await
        });
    }

    let mut ok = 0;
    let mut failed = 0;
    let mut skipped = 0;
    let mut cancelled = cancel.load(Ordering::SeqCst);

    while let Some(joined) = jobs.join_next().await {
        match joined {
            Ok(Outcome::Ok) => ok += 1,
            Ok(Outcome::Skipped) => skipped += 1,
            Ok(Outcome::Failed) => failed += 1,
            Ok(Outcome::Cancelled) | Err(_) => cancelled = true,
        }
    }

    let _ = std::fs::remove_dir_all(&job_temp);

    crate::send(
        &tx,
        Event::Complete {
            id,
            total: songs.len(),
            ok,
            failed,
            skipped,
            cancelled,
        },
    )
    .await;
}

/// One track, from search to the final file. Runs inside a worker task.
#[allow(clippy::too_many_arguments)]
async fn download_track(
    tx: &mpsc::Sender<Event>,
    id: &str,
    song: &SongMeta,
    ytdlp: &YtDlp,
    ffmpeg: &Path,
    output_dir: &Path,
    temp_dir: &Path,
    format: &str,
    options: &DownloadOptions,
    source: SearchSource,
    http: Option<&reqwest::Client>,
    index: usize,
    total: usize,
    cancel: &AtomicBool,
) -> Outcome {
    let target = output_path(output_dir, &options.output, song, format);
    queued(tx, id, &song.url, index, total).await;

    if options.overwrite == "skip" && target.is_file() {
        crate::send(
            tx,
            Event::Track {
                id: id.to_owned(),
                url: song.url.clone(),
                state: TrackState::Skipped,
                progress: 100,
                message: "Already in your library".to_owned(),
                speed: None,
                eta: None,
                error: None,
                path: Some(target.display().to_string()),
            },
        )
        .await;
        return Outcome::Skipped;
    }

    searching(tx, id, &song.url).await;

    let query = format!("{} {}", song.artist, song.title);
    let candidates = match search_with_retry(ytdlp, &query, source, cancel).await {
        Ok(candidates) => candidates,
        Err(error) => {
            // A cancelled search usually means the child was killed; do not
            // report it as a failed track.
            if cancel.load(Ordering::SeqCst) {
                return Outcome::Cancelled;
            }
            track_error(tx, id, &song.url, "Search failed", error).await;
            return Outcome::Failed;
        }
    };

    if cancel.load(Ordering::SeqCst) {
        return Outcome::Cancelled;
    }

    let Some(found) = best_match(song, &candidates) else {
        track_error(
            tx,
            id,
            &song.url,
            "No match",
            "No good YouTube match was found for this track.".to_owned(),
        )
        .await;
        return Outcome::Failed;
    };

    match download_with_retry(
        tx,
        id,
        song,
        ytdlp,
        ffmpeg,
        &found.candidate.url(),
        temp_dir,
        format,
        options,
        cancel,
    )
    .await
    {
        Ok(temp_file) => {
            track_progress(
                tx,
                id,
                &song.url,
                TrackState::Metadata,
                100,
                "Writing tags",
                None,
                None,
            )
            .await;

            let cover = if options.skip_album_art {
                None
            } else {
                fetch_cover(http, song.cover.as_deref()).await
            };
            if let Err(error) = tags::write(&temp_file, song, cover) {
                track_error(tx, id, &song.url, "Could not write tags", error).await;
                return Outcome::Failed;
            }

            match move_file(&temp_file, &target) {
                Ok(()) => {
                    crate::send(
                        tx,
                        Event::Track {
                            id: id.to_owned(),
                            url: song.url.clone(),
                            state: TrackState::Done,
                            progress: 100,
                            message: "Downloaded".to_owned(),
                            speed: None,
                            eta: None,
                            error: None,
                            path: Some(target.display().to_string()),
                        },
                    )
                    .await;
                    Outcome::Ok
                }
                Err(error) => {
                    track_error(tx, id, &song.url, "Could not save the file", error).await;
                    Outcome::Failed
                }
            }
        }
        Err(TrackError::Cancelled) => Outcome::Cancelled,
        Err(TrackError::Failed(message)) => {
            track_error(tx, id, &song.url, "Download failed", message).await;
            Outcome::Failed
        }
    }
}

/// Read songs from the cache, resolving anything the user has not loaded yet.
async fn gather_songs(
    requested: &[String],
    cache: &SongCache,
    provider: Option<&EmbedProvider>,
) -> Result<Vec<SongMeta>, String> {
    let mut songs = Vec::new();

    for url in requested {
        let cached = cache.lock().ok().and_then(|songs| songs.get(url).cloned());
        if let Some(song) = cached {
            songs.push(song);
            continue;
        }

        let Some(link) = parse_link(url) else {
            continue;
        };
        let Some(provider) = provider else {
            continue;
        };
        if let Ok(resolved) = provider.resolve(&link).await
            && let Some(song) = resolved.songs.into_iter().next()
        {
            if let Ok(mut cached) = cache.lock() {
                cached.insert(song.url.clone(), song.clone());
            }
            songs.push(song);
        }
    }

    Ok(songs)
}

/// Search with a couple of backoff retries; YouTube's bot check and network
/// hiccups are often transient while a missing tool or no results is not.
async fn search_with_retry(
    ytdlp: &YtDlp,
    query: &str,
    source: SearchSource,
    cancel: &AtomicBool,
) -> Result<Vec<Candidate>, String> {
    let mut attempt = 1;
    loop {
        match ytdlp
            .search_with_cancel(query, 5, source, Some(cancel))
            .await
        {
            Ok(candidates) => return Ok(candidates),
            Err(error) => {
                if cancel.load(Ordering::SeqCst)
                    || attempt >= retry::ATTEMPTS
                    || !retry::is_transient(&error)
                {
                    return Err(error);
                }
                if !retry::pause(retry::backoff(attempt), Some(cancel)).await {
                    return Err("Search cancelled.".to_owned());
                }
                attempt += 1;
            }
        }
    }
}

/// One extra attempt after a transient download failure (timeouts, 5xx, stalls).
#[allow(clippy::too_many_arguments)]
async fn download_with_retry(
    tx: &mpsc::Sender<Event>,
    id: &str,
    song: &SongMeta,
    ytdlp: &YtDlp,
    ffmpeg: &Path,
    video_url: &str,
    temp_dir: &Path,
    format: &str,
    options: &DownloadOptions,
    cancel: &AtomicBool,
) -> Result<PathBuf, TrackError> {
    let mut attempt = 1;
    loop {
        match download_one(
            tx, id, song, ytdlp, ffmpeg, video_url, temp_dir, format, options, cancel,
        )
        .await
        {
            Ok(file) => return Ok(file),
            Err(TrackError::Cancelled) => return Err(TrackError::Cancelled),
            Err(TrackError::Failed(message)) => {
                if attempt >= 2 || cancel.load(Ordering::SeqCst) || !retry::is_transient(&message) {
                    return Err(TrackError::Failed(message));
                }
                track_progress(
                    tx,
                    id,
                    &song.url,
                    TrackState::Downloading,
                    0,
                    "Retrying download",
                    None,
                    None,
                )
                .await;
                if !retry::pause(retry::backoff(attempt), Some(cancel)).await {
                    return Err(TrackError::Cancelled);
                }
                attempt += 1;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_one(
    tx: &mpsc::Sender<Event>,
    id: &str,
    song: &SongMeta,
    ytdlp: &YtDlp,
    ffmpeg: &Path,
    video_url: &str,
    temp_dir: &Path,
    format: &str,
    options: &DownloadOptions,
    cancel: &AtomicBool,
) -> Result<PathBuf, TrackError> {
    let video_id = video_id(video_url).unwrap_or_else(|| "track".to_owned());
    // A previous attempt may have left a partial file; start clean.
    clean_temp(temp_dir, &video_id);
    let output_template = temp_dir.join(format!("{video_id}.%(ext)s"));

    let mut command = Command::new(ytdlp.path());
    command
        .arg("--no-playlist")
        .arg("--newline")
        .arg("--no-warnings")
        .arg("-x")
        .arg("--audio-format")
        .arg(format)
        .arg("--ffmpeg-location")
        .arg(ffmpeg);
    if let Some(quality) = audio_quality(options) {
        command.arg("--audio-quality").arg(quality);
    }
    command
        .arg("--progress-template")
        .arg(PROGRESS_TEMPLATE)
        .arg("-o")
        .arg(&output_template)
        .arg(video_url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Shutdown aborts the job; never leave yt-dlp behind.
        .kill_on_drop(true);

    let mut child = command
        .spawn()
        .map_err(|error| TrackError::Failed(format!("Could not start yt-dlp: {error}")))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| TrackError::Failed("Could not read yt-dlp output.".to_owned()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| TrackError::Failed("Could not read yt-dlp errors.".to_owned()))?;

    let stderr_task = tokio::spawn(async move {
        let mut reader = stderr;
        let mut bytes = Vec::new();
        let _ = reader.read_to_end(&mut bytes).await;
        String::from_utf8_lossy(&bytes).into_owned()
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut last_emit: Option<Instant> = None;
    let started = Instant::now();
    let mut last_activity = Instant::now();
    // One timer for the whole download. Recreating a sleep inside `select!`
    // meant a chatty yt-dlp could starve the cancel check.
    let mut cancel_tick = tokio::time::interval(Duration::from_millis(250));
    cancel_tick.tick().await;

    loop {
        tokio::select! {
            biased;
            _ = cancel_tick.tick() => {
                if cancel.load(Ordering::SeqCst) {
                    stop_child(&mut child).await;
                    return Err(TrackError::Cancelled);
                }
                if last_activity.elapsed() >= DOWNLOAD_STALL_TIMEOUT
                    || started.elapsed() >= DOWNLOAD_TIMEOUT
                {
                    stop_child(&mut child).await;
                    return Err(TrackError::Failed(
                        "The download stalled or timed out. Please try again.".to_owned(),
                    ));
                }
            }
            line = lines.next_line() => {
                let line = line.map_err(|error| {
                    TrackError::Failed(format!("Could not read yt-dlp output: {error}"))
                })?;
                let Some(line) = line else { break };
                last_activity = Instant::now();

                if let Some(progress) = parse_progress(&line) {
                    let due = last_emit
                        .is_none_or(|last| last.elapsed() >= EMIT_EVERY)
                        || progress.percent >= 100;
                    if due {
                        last_emit = Some(Instant::now());
                        let (state, message) = if progress.percent >= 100 {
                            (TrackState::Converting, "Converting")
                        } else {
                            (TrackState::Downloading, "Downloading")
                        };
                        track_progress(
                            tx,
                            id,
                            &song.url,
                            state,
                            progress.percent,
                            message,
                            progress.speed,
                            progress.eta,
                        )
                        .await;
                    }
                } else if line.contains("[ExtractAudio]") || line.contains("[Metadata]") {
                    track_progress(
                        tx,
                        id,
                        &song.url,
                        TrackState::Converting,
                        100,
                        "Converting",
                        None,
                        None,
                    )
                    .await;
                }
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|error| TrackError::Failed(format!("Could not finish yt-dlp: {error}")))?;
    let stderr = stderr_task.await.unwrap_or_default();

    if !status.success() {
        return Err(TrackError::Failed(friendly_error(&stderr)));
    }

    find_downloaded(temp_dir, &video_id, format).ok_or_else(|| {
        TrackError::Failed("yt-dlp finished but the audio file was missing.".to_owned())
    })
}

async fn stop_child(child: &mut tokio::process::Child) {
    let _ = child.kill().await;
    let _ = child.wait().await;
}

/// Delete leftover temp files for this video from an earlier attempt.
fn clean_temp(temp_dir: &Path, video_id: &str) {
    let prefix = format!("{video_id}.");
    let Ok(entries) = std::fs::read_dir(temp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(&prefix))
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn find_downloaded(temp_dir: &Path, video_id: &str, format: &str) -> Option<PathBuf> {
    let expected = temp_dir.join(format!("{video_id}.{format}"));
    if expected.is_file() {
        return Some(expected);
    }

    std::fs::read_dir(temp_dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(video_id) && !name.ends_with(".part"))
        })
}

fn video_id(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    parsed
        .query_pairs()
        .find(|(key, _)| key == "v")
        .map(|(_, value)| value.into_owned())
}

struct Progress {
    percent: u8,
    speed: Option<f64>,
    eta: Option<u64>,
}

fn parse_progress(line: &str) -> Option<Progress> {
    let body = line.strip_prefix("DL ")?;
    let mut parts = body.split('|');

    let downloaded = parts.next()?.trim().parse::<f64>().ok();
    let total = parts.next()?.trim().parse::<f64>().ok();
    let speed = parts.next()?.trim().parse::<f64>().ok();
    let eta = parts.next()?.trim().parse::<u64>().ok();
    let percent_text = parts.next()?.trim().trim_end_matches('%');

    let percent = match (downloaded, total) {
        (Some(downloaded), Some(total)) if total > 0.0 => {
            (downloaded / total * 100.0).round().clamp(0.0, 100.0) as u8
        }
        _ => percent_text.parse::<f64>().ok()?.round().clamp(0.0, 100.0) as u8,
    };

    Some(Progress {
        percent,
        speed,
        eta,
    })
}

/// Cover art is a nicety: any failure just means a file without a picture.
/// Retry transient network/5xx errors once, but never fail the track.
async fn fetch_cover(http: Option<&reqwest::Client>, url: Option<&str>) -> Option<Vec<u8>> {
    let http = http?;
    let url = url?;

    let mut attempt = 1;
    loop {
        match fetch_cover_once(http, url).await {
            Ok(bytes) => return Some(bytes),
            Err(false) => return None,
            Err(true) => {
                if attempt >= COVER_ATTEMPTS {
                    return None;
                }
                tokio::time::sleep(retry::backoff(attempt)).await;
                attempt += 1;
            }
        }
    }
}

/// `Err(true)` means transient (retry), `Err(false)` means give up.
async fn fetch_cover_once(http: &reqwest::Client, url: &str) -> Result<Vec<u8>, bool> {
    let request = async {
        let response = http.get(url).send().await.map_err(|_| true)?;
        let status = response.status();
        if !status.is_success() {
            let code = status.as_u16();
            return Err(status.is_server_error() || code == 408 || code == 429);
        }
        if response
            .content_length()
            .is_some_and(|length| length as usize > MAX_COVER_BYTES)
        {
            return Err(false);
        }
        let bytes = response.bytes().await.map_err(|_| true)?;
        if bytes.is_empty() || bytes.len() > MAX_COVER_BYTES {
            return Err(false);
        }
        Ok(bytes.to_vec())
    };

    match tokio::time::timeout(COVER_TIMEOUT, request).await {
        Ok(result) => result,
        Err(_) => Err(true),
    }
}

fn friendly_error(stderr: &str) -> String {
    let last = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_start_matches("ERROR: ")
        .trim();

    if last.is_empty() {
        "Track could not be downloaded.".to_owned()
    } else if retry::is_bot_check(last) {
        "YouTube asked to confirm you're not a bot. Wait a moment and try again.".to_owned()
    } else {
        last.to_owned()
    }
}

async fn queued(tx: &mpsc::Sender<Event>, id: &str, url: &str, index: usize, total: usize) {
    crate::send(
        tx,
        Event::Track {
            id: id.to_owned(),
            url: url.to_owned(),
            state: TrackState::Queued,
            progress: 0,
            message: format!("Queued {index} of {total}"),
            speed: None,
            eta: None,
            error: None,
            path: None,
        },
    )
    .await;
}

async fn searching(tx: &mpsc::Sender<Event>, id: &str, url: &str) {
    track_progress(
        tx,
        id,
        url,
        TrackState::Searching,
        0,
        "Searching for song",
        None,
        None,
    )
    .await;
}

async fn track_error(tx: &mpsc::Sender<Event>, id: &str, url: &str, message: &str, error: String) {
    crate::send(
        tx,
        Event::Track {
            id: id.to_owned(),
            url: url.to_owned(),
            state: TrackState::Error,
            progress: 0,
            message: message.to_owned(),
            speed: None,
            eta: None,
            error: Some(error),
            path: None,
        },
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
async fn track_progress(
    tx: &mpsc::Sender<Event>,
    id: &str,
    url: &str,
    state: TrackState,
    progress: u8,
    message: &str,
    speed: Option<f64>,
    eta: Option<u64>,
) {
    crate::send(
        tx,
        Event::Track {
            id: id.to_owned(),
            url: url.to_owned(),
            state,
            progress,
            message: message.to_owned(),
            speed,
            eta,
            error: None,
            path: None,
        },
    )
    .await;
}

fn output_dir(options: &DownloadOptions) -> PathBuf {
    let configured = options.output_dir.trim();
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }

    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    home.join("Downloads").join("SpotifyDL")
}

fn audio_format(options: &DownloadOptions) -> &str {
    match options.format.as_str() {
        "mp3" | "m4a" | "flac" | "ogg" | "opus" | "wav" => &options.format,
        _ => "mp3",
    }
}

fn audio_quality(options: &DownloadOptions) -> Option<String> {
    // Lossless formats keep their native quality; the bitrate buttons are
    // disabled for them in the UI too.
    if matches!(audio_format(options), "flac" | "wav") {
        return None;
    }

    let value = options.bitrate.trim().trim_end_matches(['k', 'K']);
    if value.is_empty() || !value.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("{value}K"))
}

fn output_path(output_dir: &Path, template: &str, song: &SongMeta, ext: &str) -> PathBuf {
    let template = if template.trim().is_empty() {
        "{artists} - {title}.{output-ext}"
    } else {
        template
    };

    let rendered = fill_template(template, song, ext);
    let mut relative = PathBuf::new();
    for segment in rendered.split(['/', '\\']) {
        let segment = sanitize_segment(segment);
        if segment.is_empty() || segment == "." || segment == ".." {
            continue;
        }
        relative.push(segment);
    }

    if relative.as_os_str().is_empty() {
        relative.push(sanitize_segment(&format!(
            "{} - {}",
            song.artist, song.title
        )));
    }

    let file_name = relative
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("track")
        .to_owned();
    let lower = file_name.to_lowercase();
    if !AUDIO_EXTENSIONS
        .iter()
        .any(|extension| lower.ends_with(&format!(".{extension}")))
    {
        relative.set_file_name(format!("{file_name}.{ext}"));
    }

    output_dir.join(relative)
}

fn fill_template(template: &str, song: &SongMeta, ext: &str) -> String {
    let artists = if song.artists.is_empty() {
        song.artist.clone()
    } else {
        song.artists.join(", ")
    };

    let pairs = [
        ("{artists}", sanitize_segment(&artists)),
        ("{artist}", sanitize_segment(&song.artist)),
        ("{title}", sanitize_segment(&song.title)),
        ("{album}", sanitize_segment(&song.album)),
        ("{year}", song.year.to_string()),
        ("{track-number}", song.track_number.to_string()),
        ("{output-ext}", ext.to_owned()),
        ("{ext}", ext.to_owned()),
    ];

    let mut text = template.to_owned();
    for (key, value) in pairs {
        text = text.replace(key, &value);
    }
    text
}

fn sanitize_segment(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for character in raw.chars() {
        if character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
        {
            cleaned.push(' ');
        } else {
            cleaned.push(character);
        }
    }

    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed
        .trim_matches(|character| character == ' ' || character == '.')
        .to_owned();
    let limited: String = trimmed.chars().take(MAX_SEGMENT).collect();

    match limited.to_ascii_uppercase().as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => format!("_{limited}"),
        _ => limited,
    }
}

fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create the output folder: {error}"))?;
    }

    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }

    // Different drive: copy, then remove the temp file.
    std::fs::copy(from, to).map_err(|error| format!("Could not save the file: {error}"))?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

/// What one worker did, so the job can build the `complete` summary.
enum Outcome {
    Ok,
    Skipped,
    Failed,
    Cancelled,
}

enum TrackError {
    Cancelled,
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::LinkKind;

    fn song(title: &str, artist: &str) -> SongMeta {
        SongMeta {
            url: "https://open.spotify.com/track/test".to_owned(),
            id: "test".to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            artists: vec![artist.to_owned()],
            album: "Album".to_owned(),
            duration: 200,
            cover: None,
            year: 2024,
            explicit: false,
            track_number: 3,
            list_name: None,
            list_url: None,
            list_position: None,
            list_length: None,
            kind: LinkKind::Track,
        }
    }

    #[test]
    fn renders_the_default_template() {
        let path = output_path(
            Path::new("C:\\Music"),
            "{artists} - {title}.{output-ext}",
            &song("A/B", "Artist"),
            "mp3",
        );
        assert_eq!(path, Path::new("C:\\Music\\Artist - A B.mp3"));
    }

    #[test]
    fn keeps_folders_but_blocks_traversal() {
        let path = output_path(
            Path::new("C:\\Music"),
            "{album}/{title}",
            &song("Song", "Artist"),
            "mp3",
        );
        assert_eq!(path, Path::new("C:\\Music\\Album\\Song.mp3"));

        let tricky = output_path(
            Path::new("C:\\Music"),
            "../{title}",
            &song("Song", "Artist"),
            "mp3",
        );
        assert_eq!(tricky, Path::new("C:\\Music\\Song.mp3"));
    }

    #[test]
    fn appends_a_missing_extension() {
        let path = output_path(
            Path::new("C:\\Music"),
            "{title}",
            &song("Song", "Artist"),
            "flac",
        );
        assert_eq!(path, Path::new("C:\\Music\\Song.flac"));
    }

    #[test]
    fn parses_progress_lines() {
        let progress = parse_progress("DL 1024|4096|512.5|3| 25.0%").expect("progress");
        assert_eq!(progress.percent, 25);
        assert_eq!(progress.speed, Some(512.5));
        assert_eq!(progress.eta, Some(3));

        let unknown = parse_progress("DL NA|NA|NA|NA| 42.0%").expect("progress");
        assert_eq!(unknown.percent, 42);
        assert_eq!(unknown.speed, None);
        assert_eq!(unknown.eta, None);
    }

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(sanitize_segment("A:B*C?"), "A B C");
        assert_eq!(sanitize_segment("  ..  "), "");
        assert_eq!(sanitize_segment("CON"), "_CON");
    }

    #[test]
    fn shortens_the_bot_check_error() {
        let stderr = "ERROR: [youtube] abc: Sign in to confirm you\u{2019}re not a bot. See https://example.com";
        assert_eq!(
            friendly_error(stderr),
            "YouTube asked to confirm you're not a bot. Wait a moment and try again."
        );
        assert_eq!(friendly_error(""), "Track could not be downloaded.");
        assert_eq!(
            friendly_error("ERROR: Video unavailable\n"),
            "Video unavailable"
        );
    }

    #[test]
    fn cleans_only_this_videos_temp_files() {
        let dir = std::env::temp_dir().join(format!("spotdl-clean-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("abc.mp3"), b"x").unwrap();
        std::fs::write(dir.join("abc.part"), b"x").unwrap();
        std::fs::write(dir.join("abc.mp3.part"), b"x").unwrap();
        std::fs::write(dir.join("other.mp3"), b"x").unwrap();

        clean_temp(&dir, "abc");

        assert!(!dir.join("abc.mp3").exists());
        assert!(!dir.join("abc.part").exists());
        assert!(!dir.join("abc.mp3.part").exists());
        assert!(dir.join("other.mp3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_the_bitrate() {
        let mut options = DownloadOptions::default();
        assert_eq!(audio_quality(&options), Some("320K".to_owned()));
        options.bitrate = "128k".to_owned();
        assert_eq!(audio_quality(&options), Some("128K".to_owned()));
        options.format = "m4a".to_owned();
        assert_eq!(audio_quality(&options), Some("128K".to_owned()));
        for lossless in ["flac", "wav"] {
            options.format = lossless.to_owned();
            assert_eq!(audio_quality(&options), None);
        }
    }
}
