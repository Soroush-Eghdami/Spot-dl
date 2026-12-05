//! The stdin/stdout contract with Electron. Kept in one file so the shapes
//! are easy to compare with `docs/protocol.md`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

#[derive(Debug, Serialize)]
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

#[derive(Debug, Serialize)]
pub struct FfmpegInfo {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct EngineInfo {
    pub engine: String,
    pub version: String,
    pub ytdlp: Option<String>,
    pub ffmpeg: FfmpegInfo,
}

/// One line to Electron. `event` decides the shape.
#[derive(Debug, Serialize)]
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
}

pub fn engine_info() -> EngineInfo {
    let ytdlp = first_line("yt-dlp", "--version");
    let ffmpeg_version = first_line("ffmpeg", "-version");
    EngineInfo {
        engine: "rust".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        ytdlp,
        ffmpeg: FfmpegInfo {
            available: ffmpeg_version.is_some(),
            path: None,
            version: ffmpeg_version,
        },
    }
}

/// First line of a tool's version output, if the tool exists.
fn first_line(program: &str, arg: &str) -> Option<String> {
    let output = std::process::Command::new(program).arg(arg).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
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

    #[test]
    fn ready_flattens_engine_info() {
        let value = serde_json::to_value(Event::Ready(engine_info())).unwrap();
        assert_eq!(value["event"], "ready");
        assert_eq!(value["engine"], "rust");
        assert!(value.get("ffmpeg").is_some());
    }
}
