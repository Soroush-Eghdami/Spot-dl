//! Rust port of the SpotifyDL backend.
//!
//! One task reads stdin, one task owns stdout. Resolve jobs run in the
//! background so `cancel` and `shutdown` can still be handled.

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

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use download::SongCache;
use metadata::{EmbedProvider, MetadataProvider, parse_link};
use protocol::{
    Collection, Command, EngineInfo, Event, bye_event, engine_info, error_event, ok_event,
};

/// Events are small; 256 queued is plenty even while resolving.
const CHANNEL_SIZE: usize = 256;

/// Only one resolve/download job at a time, same rule as the Python backend.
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

/// Everything a command needs besides the event channel and job set.
struct State {
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    cache: SongCache,
    /// Computed once: `yt-dlp --version` is slow, and `ping` should be fast.
    info: Arc<EngineInfo>,
}

pub(crate) async fn send(tx: &mpsc::Sender<Event>, event: Event) {
    // A closed channel means the writer is gone; nothing useful to do.
    let _ = tx.send(event).await;
}

async fn resolve_job(tx: mpsc::Sender<Event>, id: String, raw_urls: Vec<String>, cache: SongCache) {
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
        send(
            &tx,
            error_event(Some(id), "Paste at least one Spotify link first."),
        )
        .await;
        return;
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
        Err(error) => {
            send(&tx, error_event(Some(id), error)).await;
            return;
        }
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
        send(&tx, error_event(Some(id), message)).await;
        return;
    }

    send(
        &tx,
        Event::Resolved {
            id,
            songs,
            collections,
        },
    )
    .await;
}

async fn dispatch(
    tx: &mpsc::Sender<Event>,
    jobs: &mut JoinSet<()>,
    state: &State,
    command: Command,
) -> bool {
    match command {
        Command::Ping { id } => {
            let data = serde_json::to_value(&*state.info).unwrap_or(Value::Null);
            send(tx, Event::Result { id, data }).await;
        }
        Command::Resolve { id, urls } => {
            let tx = tx.clone();
            let busy = Arc::clone(&state.busy);
            let cache = Arc::clone(&state.cache);
            jobs.spawn(async move {
                let Some(_busy) = Busy::acquire(busy) else {
                    send(
                        &tx,
                        error_event(
                            Some(id),
                            "Another job is still running. Wait for it to finish.",
                        ),
                    )
                    .await;
                    return;
                };
                resolve_job(tx, id, urls, cache).await;
            });
        }
        Command::Download { id, urls, options } => {
            let tx = tx.clone();
            let busy = Arc::clone(&state.busy);
            let cancel = Arc::clone(&state.cancel);
            let cache = Arc::clone(&state.cache);
            jobs.spawn(async move {
                let Some(_busy) = Busy::acquire(busy) else {
                    send(
                        &tx,
                        error_event(
                            Some(id),
                            "Another job is still running. Wait for it to finish.",
                        ),
                    )
                    .await;
                    return;
                };
                download::run(tx, id, urls, options, cache, cancel).await;
            });
        }
        Command::Cancel { id } => {
            state.cancel.store(true, Ordering::SeqCst);
            send(tx, ok_event(id)).await;
        }
        Command::Shutdown { id } => {
            send(tx, bye_event(id)).await;
            return true;
        }
    }
    false
}

#[tokio::main]
async fn main() {
    let (tx, mut rx) = mpsc::channel::<Event>(CHANNEL_SIZE);

    // Only this task writes to stdout. Everything else sends events here.
    let writer = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(event) = rx.recv().await {
            let Ok(line) = serde_json::to_string(&event) else {
                continue;
            };
            if stdout.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdout.write_all(b"\n").await.is_err() {
                break;
            }
            if stdout.flush().await.is_err() {
                break;
            }
        }
    });

    send(&tx, Event::Booting).await;

    let info = Arc::new(engine_info().await);
    send(&tx, Event::Ready((*info).clone())).await;

    let mut jobs: JoinSet<()> = JoinSet::new();
    let state = State {
        busy: Arc::new(AtomicBool::new(false)),
        cancel: Arc::new(AtomicBool::new(false)),
        cache: Arc::new(Mutex::new(HashMap::new())),
        info,
    };
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    loop {
        // Reap finished jobs so the set does not grow forever.
        while jobs.try_join_next().is_some() {}

        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break, // stdin closed: Electron is gone
            Err(_) => break,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Not JSON at all: there is no id to answer, so ignore it.
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };

        let command = match serde_json::from_value::<Command>(value.clone()) {
            Ok(command) => command,
            Err(err) => {
                let id = value.get("id").and_then(Value::as_str).map(str::to_owned);
                let message = match value.get("cmd").and_then(Value::as_str) {
                    Some(cmd) => format!("Unknown command: {cmd}"),
                    None => err.to_string(),
                };
                send(&tx, error_event(id, message)).await;
                continue;
            }
        };

        if dispatch(&tx, &mut jobs, &state, command).await {
            break;
        }
    }

    // Stop background jobs, then let the writer drain and flush.
    jobs.shutdown().await;
    drop(tx);
    let _ = writer.await;
}
