//! Rust port of the SpotifyDL backend.
//!
//! Phase 1.3: async loop. One task reads stdin, one task owns stdout.
//! Events travel through a bounded channel so lines can never interleave.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

/// Events are small; 256 queued is plenty even while downloading.
const CHANNEL_SIZE: usize = 256;

/// One line from Electron. `cmd` decides which variant we get.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
enum Command {
    Ping {
        id: String,
    },
    Resolve {
        id: String,
        #[serde(default)]
        #[allow(dead_code)] // used once resolve lands
        urls: Vec<String>,
    },
    Download {
        id: String,
        #[serde(default)]
        #[allow(dead_code)] // used once download lands
        urls: Vec<String>,
    },
    Cancel {
        id: String,
    },
    Shutdown {
        id: String,
    },
}

#[derive(Debug, Serialize)]
struct FfmpegInfo {
    available: bool,
    path: Option<String>,
    version: Option<String>,
}

#[derive(Debug, Serialize)]
struct EngineInfo {
    spotdl: String,
    ytdlp: Option<String>,
    python: String,
    ffmpeg: FfmpegInfo,
}

/// One line to Electron. `event` decides the shape.
#[derive(Debug, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
enum Event {
    Booting,
    Ready(EngineInfo),
    Result {
        id: String,
        data: Value,
    },
    Error {
        id: Option<String>,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

fn engine_info() -> EngineInfo {
    EngineInfo {
        spotdl: format!("rust-{}", env!("CARGO_PKG_VERSION")),
        ytdlp: None,
        python: "not used".to_owned(),
        ffmpeg: FfmpegInfo {
            available: false,
            path: None,
            version: None,
        },
    }
}

fn error_event(id: Option<String>, message: impl Into<String>) -> Event {
    Event::Error {
        id,
        message: message.into(),
        detail: None,
    }
}

async fn send(tx: &mpsc::Sender<Event>, event: Event) {
    // A closed channel means the writer is gone; nothing useful to do.
    let _ = tx.send(event).await;
}

async fn dispatch(tx: &mpsc::Sender<Event>, command: Command) -> bool {
    match command {
        Command::Ping { id } => {
            let data = serde_json::to_value(engine_info()).unwrap_or(Value::Null);
            send(tx, Event::Result { id, data }).await;
        }
        Command::Resolve { id, .. } => {
            send(tx, error_event(Some(id), "Resolve is not ready yet.")).await;
        }
        Command::Download { id, .. } => {
            send(tx, error_event(Some(id), "Download is not ready yet.")).await;
        }
        Command::Cancel { id } => {
            send(
                tx,
                Event::Result {
                    id,
                    data: json!({ "ok": true }),
                },
            )
            .await;
        }
        Command::Shutdown { id } => {
            send(
                tx,
                Event::Result {
                    id,
                    data: json!({ "bye": true }),
                },
            )
            .await;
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
    send(&tx, Event::Ready(engine_info())).await;

    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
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

        if dispatch(&tx, command).await {
            break;
        }
    }

    // Dropping the last sender lets the writer finish and flush.
    drop(tx);
    let _ = writer.await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Command, serde_json::Error> {
        serde_json::from_str(line)
    }

    #[test]
    fn parses_every_command() {
        assert!(matches!(
            parse(r#"{"id":"1","cmd":"ping"}"#),
            Ok(Command::Ping { .. })
        ));
        assert!(matches!(
            parse(r#"{"id":"2","cmd":"resolve","urls":["a"]}"#),
            Ok(Command::Resolve { .. })
        ));
        assert!(matches!(
            parse(r#"{"id":"3","cmd":"download","urls":["a"]}"#),
            Ok(Command::Download { .. })
        ));
        assert!(matches!(
            parse(r#"{"id":"4","cmd":"cancel"}"#),
            Ok(Command::Cancel { .. })
        ));
        assert!(matches!(
            parse(r#"{"id":"5","cmd":"shutdown"}"#),
            Ok(Command::Shutdown { .. })
        ));
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(parse(r#"{"id":"1","cmd":"explode"}"#).is_err());
    }

    #[test]
    fn ready_flattens_engine_info() {
        let value = serde_json::to_value(Event::Ready(engine_info())).unwrap();
        assert_eq!(value["event"], "ready");
        assert!(value.get("spotdl").is_some());
        assert!(value.get("ffmpeg").is_some());
    }
}
