//! Rust port of the SpotifyDL backend.
//!
//! Phase 1.2: the protocol is typed. Commands are an enum, so the compiler
//! makes sure every command is handled. Bad input becomes an error event.

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

fn emit(out: &mut impl Write, event: &Event) {
    if let Ok(line) = serde_json::to_string(event) {
        // stdout is protocol-only: one object per line, then flush.
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

fn error_event(id: Option<String>, message: impl Into<String>) -> Event {
    Event::Error {
        id,
        message: message.into(),
        detail: None,
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    emit(&mut stdout, &Event::Booting);
    emit(&mut stdout, &Event::Ready(engine_info()));

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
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
                emit(&mut stdout, &error_event(id, message));
                continue;
            }
        };

        match command {
            Command::Ping { id } => {
                let data = serde_json::to_value(engine_info()).unwrap_or(Value::Null);
                emit(&mut stdout, &Event::Result { id, data });
            }
            Command::Resolve { id, .. } => {
                emit(
                    &mut stdout,
                    &error_event(Some(id), "Resolve is not ready yet."),
                );
            }
            Command::Download { id, .. } => {
                emit(
                    &mut stdout,
                    &error_event(Some(id), "Download is not ready yet."),
                );
            }
            Command::Cancel { id } => {
                emit(
                    &mut stdout,
                    &Event::Result {
                        id,
                        data: json!({ "ok": true }),
                    },
                );
            }
            Command::Shutdown { id } => {
                emit(
                    &mut stdout,
                    &Event::Result {
                        id,
                        data: json!({ "bye": true }),
                    },
                );
                break;
            }
        }
    }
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
