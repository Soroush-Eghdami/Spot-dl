//! JSON-lines stdin/stdout wrapper around the SpotifyDL engine library.
//!
//! Tauri calls the library directly; this binary keeps the old protocol for
//! Electron and for testing without a UI.

use std::sync::Arc;

use serde_json::Value;
use spotdl_backend::{Command, Engine, Event, bye_event, ok_event};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

/// Events are small; 256 queued is plenty even while resolving.
const CHANNEL_SIZE: usize = 256;

async fn send(tx: &mpsc::Sender<Event>, event: Event) {
    let _ = tx.send(event).await;
}

async fn dispatch(
    tx: &mpsc::Sender<Event>,
    jobs: &mut JoinSet<()>,
    engine: &Arc<Engine>,
    command: Command,
) -> bool {
    match command {
        Command::Ping { id } => {
            let data = serde_json::to_value(engine.info()).unwrap_or(Value::Null);
            send(tx, Event::Result { id, data }).await;
        }
        Command::Resolve { id, urls } => {
            let tx = tx.clone();
            let engine = Arc::clone(engine);
            jobs.spawn(async move {
                let _ = engine.resolve(id, urls, tx).await;
            });
        }
        Command::Download { id, urls, options } => {
            let tx = tx.clone();
            let engine = Arc::clone(engine);
            jobs.spawn(async move {
                let _ = engine.download(id, urls, options, tx).await;
            });
        }
        Command::Cancel { id } => {
            engine.cancel();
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

    let engine = Arc::new(Engine::new().await);
    send(&tx, Event::Ready(engine.info().clone())).await;

    let mut jobs: JoinSet<()> = JoinSet::new();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();

    loop {
        // Reap finished jobs so the set does not grow forever.
        while jobs.try_join_next().is_some() {}

        let line = match lines.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break, // stdin closed: the parent is gone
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
                send(&tx, spotdl_backend::error_event(id, message)).await;
                continue;
            }
        };

        if dispatch(&tx, &mut jobs, &engine, command).await {
            break;
        }
    }

    // Stop background jobs, then let the writer drain and flush.
    jobs.shutdown().await;
    drop(tx);
    let _ = writer.await;
}
