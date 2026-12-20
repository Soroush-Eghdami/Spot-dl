//! The stdin/stdout contract with Electron. Kept in one file so the shapes
//! are easy to compare with `docs/protocol.md`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::tools;

/// One line from Electron. `cmd` decides which variant we get.
#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Command {
    Ping {
        id: String,
    },
    Resolve {
        id: String,
        #[serde(default)]
        urls: Vec<String>,
    },
    Download {
        id: String,
        #[serde(default)]
        urls: Vec<String>,
        #[serde(default)]
        options: DownloadOptions,
    },
    Cancel {
        id: String,
    },
    Shutdown {
        id: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DownloadOptions {
    pub output_dir: String,
    pub format: String,
    pub bitrate: String,
    #[allow(dead_code)] // the audio source arrives with 1.10
    pub audio_provider: String,
    pub overwrite: String,
    #[allow(dead_code)] // concurrency arrives with 1.9
    pub threads: usize,
    #[allow(dead_code)] // lyrics arrive later
    pub generate_lrc: bool,
    pub skip_album_art: bool,
    pub output: String,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            output_dir: String::new(),
            format: "mp3".to_owned(),
            bitrate: "320k".to_owned(),
            audio_provider: "youtube-music".to_owned(),
            overwrite: "skip".to_owned(),
            threads: 4,
            generate_lrc: false,
            skip_album_art: false,
            output: "{artists} - {title}.{output-ext}".to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Track,
    Album,
    Playlist,
    Artist,
    Episode,
    Link,
}

impl LinkKind {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Track => "track",
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Artist => "artist",
            Self::Episode => "episode",
            Self::Link => "link",
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        match slug {
            "track" => Some(Self::Track),
            "album" => Some(Self::Album),
            "playlist" => Some(Self::Playlist),
            "artist" => Some(Self::Artist),
            "episode" => Some(Self::Episode),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SongMeta {
    pub url: String,
    pub id: String,
    pub title: String,
    pub artist: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration: u64,
    pub cover: Option<String>,
    pub year: i32,
    pub explicit: bool,
    pub track_number: u32,
    pub list_name: Option<String>,
    pub list_url: Option<String>,
    pub list_position: Option<u32>,
    pub list_length: Option<u32>,
    pub kind: LinkKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Collection {
    pub url: String,
    pub kind: LinkKind,
    pub name: String,
    pub cover: Option<String>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FfmpegInfo {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineInfo {
    pub engine: String,
    pub version: String,
    pub ytdlp: Option<String>,
    pub ffmpeg: FfmpegInfo,
}

/// Returned by the library `resolve` call. The stdout wrapper sends the same
/// information as a `resolved` event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveResult {
    pub songs: Vec<SongMeta>,
    pub collections: Vec<Collection>,
}

/// Returned by the library `download` call. The stdout wrapper sends the same
/// numbers as a `complete` event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadResult {
    pub total: usize,
    pub ok: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: bool,
}

/// Per-track state in a download job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(dead_code)] // the full state set comes from protocol.md
pub enum TrackState {
    Queued,
    Searching,
    Metadata,
    Downloading,
    Converting,
    Done,
    Skipped,
    Error,
    Cancelled,
}

/// One event for the UI. `event` decides the shape.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "kebab-case")]
pub enum Event {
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
    Resolving {
        id: String,
        total: usize,
    },
    Progress {
        id: String,
        step: usize,
        total: usize,
        message: String,
    },
    Resolved {
        id: String,
        songs: Vec<SongMeta>,
        collections: Vec<Collection>,
    },
    DownloadStart {
        id: String,
        total: usize,
        #[serde(rename = "outputDir")]
        output_dir: String,
    },
    Track {
        id: String,
        url: String,
        state: TrackState,
        progress: u8,
        message: String,
        speed: Option<f64>,
        eta: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    Complete {
        id: String,
        total: usize,
        ok: usize,
        failed: usize,
        skipped: usize,
        cancelled: bool,
    },
}

/// Tool versions are probed with a short timeout so a stuck sidecar cannot
/// block startup (or `ready`).
pub async fn engine_info() -> EngineInfo {
    let ffmpeg_path = tools::locate_ffmpeg();
    let (ytdlp, ffmpeg_version) = tokio::join!(tools::ytdlp_version(), tools::ffmpeg_version());
    EngineInfo {
        engine: "rust".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        ytdlp,
        ffmpeg: FfmpegInfo {
            available: ffmpeg_version.is_some(),
            path: ffmpeg_path.map(|path| path.display().to_string()),
            version: ffmpeg_version,
        },
    }
}

pub fn error_event(id: Option<String>, message: impl Into<String>) -> Event {
    Event::Error {
        id,
        message: message.into(),
        detail: None,
    }
}

pub fn ok_event(id: String) -> Event {
    Event::Result {
        id,
        data: json!({ "ok": true }),
    }
}

pub fn bye_event(id: String) -> Event {
    Event::Result {
        id,
        data: json!({ "bye": true }),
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
    fn ignores_extra_spotify_field() {
        let command = parse(
            r#"{"id":"2","cmd":"resolve","urls":[],"spotify":{"clientId":"a","clientSecret":"b"}}"#,
        )
        .unwrap();
        assert!(matches!(command, Command::Resolve { .. }));
    }

    #[test]
    fn rejects_unknown_command() {
        assert!(parse(r#"{"id":"1","cmd":"explode"}"#).is_err());
    }

    #[tokio::test]
    async fn ready_flattens_engine_info() {
        let value = serde_json::to_value(Event::Ready(engine_info().await)).unwrap();
        assert_eq!(value["event"], "ready");
        assert_eq!(value["engine"], "rust");
        assert!(value.get("ffmpeg").is_some());
    }

    #[test]
    fn credentials_do_not_survive_parsing() {
        let command = parse(
            r#"{"id":"2","cmd":"resolve","urls":[],"spotify":{"clientId":"MY-ID","clientSecret":"MY-SECRET"}}"#,
        )
        .unwrap();
        let debug = format!("{command:?}");
        assert!(!debug.contains("MY-SECRET"));
        assert!(!debug.contains("MY-ID"));
    }
}
