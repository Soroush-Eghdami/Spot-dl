//! Rust port of the SpotifyDL backend.
//!
//! Phase 1.1: read one command per line on stdin and answer `ping`.
//! Everything else is ignored for now -- walk before running.

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Garbage in is ignored: the loop has to survive bad input.
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };

        if message.get("cmd").and_then(Value::as_str) == Some("ping") {
            let id = message.get("id").cloned().unwrap_or(Value::Null);
            let reply = json!({
                "event": "result",
                "id": id,
                "data": {
                    "spotdl": format!("rust-{}", env!("CARGO_PKG_VERSION")),
                    "ytdlp": null,
                    "python": "not used",
                    "ffmpeg": { "available": false, "path": null, "version": null }
                }
            });

            // stdout is protocol-only: one JSON object per line, then flush.
            let _ = writeln!(stdout, "{reply}");
            let _ = stdout.flush();
        }
    }
}
