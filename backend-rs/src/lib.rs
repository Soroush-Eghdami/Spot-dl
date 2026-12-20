//! SpotifyDL's Rust download engine.
//!
//! The engine is a plain library: Tauri calls it in-process, and the
//! `spotdl-backend` binary wraps the same API in the old JSON-lines protocol.
//! Jobs take an [`mpsc::Sender`] and report progress as [`Event`] values.

mod download;
mod matcher;
mod metadata;
mod protocol;
mod retry;
mod source;
mod tags;
mod tools;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc;

pub use protocol::{
    Collection, Command, DownloadOptions, DownloadResult, EngineInfo, Event, FfmpegInfo, LinkKind,
    ResolveResult, SongMeta, TrackState, bye_event, error_event, ok_event,
};

use download::SongCache;
use metadata::{EmbedProvider, MetadataProvider, parse_link};
use protocol::engine_info;

/// Only one resolve/download job runs at a time, same rule as before.
struct Busy(Arc<AtomicBool>);

impl Busy {
    fn acquire(flag: Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub(crate) async fn send(tx: &mpsc::Sender<Event>, event: Event) {
    // A closed channel means the receiver is gone; nothing useful to do.
    let _ = tx.send(event).await;
}

/// Report a job-level failure as an event and as an `Err` for callers that
/// want a typed result.
pub(crate) async fn fail<T>(
    tx: &mpsc::Sender<Event>,
    id: Option<String>,
    message: impl Into<String>,
) -> Result<T, String> {
    let message = message.into();
    send(tx, error_event(id, message.clone())).await;
    Err(message)
}

/// The engine owns the job slot, cancel flag, resolved-song cache and tool
/// info. Create one with [`Engine::new`] and share it behind an `Arc`.
pub struct Engine {
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    cache: SongCache,
    info: Arc<EngineInfo>,
}

impl Engine {
    /// Detect `yt-dlp`/`ffmpeg` once at startup; both probes are async and
    /// time out quickly if a tool hangs.
    pub async fn new() -> Self {
        Self {
            busy: Arc::new(AtomicBool::new(false)),
            cancel: Arc::new(AtomicBool::new(false)),
            cache: Arc::new(Mutex::new(HashMap::new())),
            info: Arc::new(engine_info().await),
        }
    }

    pub fn info(&self) -> &EngineInfo {
        &self.info
    }

    /// Ask the running download to stop. Cooperative: workers check this flag
    /// and kill their child processes.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Resolve Spotify links and emit `resolving`, `progress` and either
    /// `resolved` or `error` events on `tx`.
    pub async fn resolve(
        &self,
        id: String,
        urls: Vec<String>,
        tx: mpsc::Sender<Event>,
    ) -> Result<ResolveResult, String> {
        let Some(_busy) = Busy::acquire(Arc::clone(&self.busy)) else {
            return fail(
                &tx,
                Some(id),
                "Another job is still running. Wait for it to finish.",
            )
            .await;
        };
        resolve_job(tx, id, urls, Arc::clone(&self.cache)).await
    }

    /// Download resolved tracks and emit `download-start`, `track` and either
    /// `complete` or `error` events on `tx`.
    pub async fn download(
        &self,
        id: String,
        urls: Vec<String>,
        options: DownloadOptions,
        tx: mpsc::Sender<Event>,
    ) -> Result<DownloadResult, String> {
        let Some(_busy) = Busy::acquire(Arc::clone(&self.busy)) else {
            return fail(
                &tx,
                Some(id),
                "Another job is still running. Wait for it to finish.",
            )
            .await;
        };
        download::run(
            tx,
            id,
            urls,
            options,
            Arc::clone(&self.cache),
            Arc::clone(&self.cancel),
        )
        .await
    }
}

async fn resolve_job(
    tx: mpsc::Sender<Event>,
    id: String,
    raw_urls: Vec<String>,
    cache: SongCache,
) -> Result<ResolveResult, String> {
    let mut links = Vec::new();
    let mut seen = HashSet::new();
    for raw in &raw_urls {
        if let Some(link) = parse_link(raw)
            && seen.insert(link.url())
        {
            links.push(link);
        }
    }

    if links.is_empty() {
        return fail(&tx, Some(id), "Paste at least one Spotify link first.").await;
    }

    send(
        &tx,
        Event::Resolving {
            id: id.clone(),
            total: links.len(),
        },
    )
    .await;

    // The UI replaces its track list on each resolve, so the cache only has to
    // hold the current result set. Clearing here keeps it bounded on long runs.
    if let Ok(mut cache) = cache.lock() {
        cache.clear();
    }

    let provider = match EmbedProvider::new() {
        Ok(provider) => provider,
        Err(error) => return fail(&tx, Some(id), error).await,
    };

    let mut collections = Vec::new();
    let mut songs = Vec::new();
    let mut seen_songs = HashSet::new();

    for (index, link) in links.iter().enumerate() {
        send(
            &tx,
            Event::Progress {
                id: id.clone(),
                step: index + 1,
                total: links.len(),
                message: format!(
                    "Reading {} {} of {}",
                    link.kind.slug(),
                    index + 1,
                    links.len()
                ),
            },
        )
        .await;

        match provider.resolve(link).await {
            Ok(resolved) => {
                let count = resolved.songs.len();
                collections.push(Collection {
                    url: link.url(),
                    kind: link.kind,
                    name: resolved.name,
                    cover: resolved.cover,
                    count,
                    error: None,
                });
                for song in resolved.songs {
                    // The same song can appear in more than one link.
                    if seen_songs.insert(song.url.clone()) {
                        if let Ok(mut cache) = cache.lock() {
                            cache.insert(song.url.clone(), song.clone());
                        }
                        songs.push(song);
                    }
                }
            }
            Err(error) => {
                collections.push(Collection {
                    url: link.url(),
                    kind: link.kind,
                    name: link.url(),
                    cover: None,
                    count: 0,
                    error: Some(error),
                });
            }
        }
    }

    if songs.is_empty() {
        let message = collections
            .iter()
            .find_map(|collection| collection.error.clone())
            .unwrap_or_else(|| "No tracks could be resolved.".to_owned());
        return fail(&tx, Some(id), message).await;
    }

    send(
        &tx,
        Event::Resolved {
            id,
            songs: songs.clone(),
            collections: collections.clone(),
        },
    )
    .await;

    Ok(ResolveResult { songs, collections })
}
