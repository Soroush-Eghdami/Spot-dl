//! Spawning `yt-dlp` for the matching search.
//!
//! We only ask for JSON metadata here. Downloading is a separate job (1.7).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tokio::process::Command;

use crate::matcher::Candidate;
use crate::retry;
use crate::tools;

/// How long a five-result search may take before we give up.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(60);

/// Where the audio search runs. The settings offer five providers; only the
/// ones `yt-dlp` can search without extra credentials are mapped here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchSource {
    YouTube,
    SoundCloud,
}

impl SearchSource {
    pub fn parse(provider: &str) -> Result<Self, String> {
        let normalized = provider.trim().to_ascii_lowercase();
        match normalized.as_str() {
            "" | "youtube" | "youtube-music" | "youtube music" => Ok(Self::YouTube),
            "soundcloud" => Ok(Self::SoundCloud),
            "bandcamp" | "piped" => Err(format!(
                "Audio source \"{provider}\" is not supported by the Rust engine yet. Pick YouTube Music, YouTube, or SoundCloud."
            )),
            _ => Err(format!("Unknown audio source \"{provider}\".")),
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::YouTube => "ytsearch",
            Self::SoundCloud => "scsearch",
        }
    }
}

#[derive(Clone)]
pub struct YtDlp {
    path: PathBuf,
}

impl YtDlp {
    /// Find the sidecar or explain what is missing.
    pub fn locate() -> Result<Self, String> {
        match tools::locate_ytdlp() {
            Some(path) => Ok(Self { path }),
            None => Err(
                "yt-dlp was not found. Install it, put it next to the app, or set YTDLP_PATH."
                    .to_owned(),
            ),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Run `ytsearchN:<query>` and parse each JSON line. Stops early when the
    /// job's cancel flag is set; dropping the future also kills the child
    /// (`kill_on_drop`).
    pub async fn search_with_cancel(
        &self,
        query: &str,
        limit: usize,
        source: SearchSource,
        cancel: Option<&AtomicBool>,
    ) -> Result<Vec<Candidate>, String> {
        let target = format!("{}{limit}:{query}", source.prefix());

        let mut command = Command::new(&self.path);
        command
            .args([
                "--dump-json",
                "--skip-download",
                "--no-playlist",
                "--no-warnings",
                "--no-progress",
            ])
            .arg(&target)
            .stdin(Stdio::null())
            // If the timeout, cancel or a shutdown drops this future, do not
            // leave yt-dlp running in the background.
            .kill_on_drop(true);

        let run = command.output();
        tokio::pin!(run);

        let deadline = Instant::now() + SEARCH_TIMEOUT;
        let mut ticker = tokio::time::interval(Duration::from_millis(200));
        ticker.tick().await;

        let output = loop {
            tokio::select! {
                result = &mut run => {
                    break result.map_err(|error| format!("Could not start yt-dlp: {error}"))?;
                }
                _ = ticker.tick() => {
                    if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                        return Err("Search cancelled.".to_owned());
                    }
                    if Instant::now() >= deadline {
                        return Err("YouTube took too long to answer. Please try again.".to_owned());
                    }
                }
            }
        };

        if !output.status.success() {
            return Err(friendly_error(&String::from_utf8_lossy(&output.stderr)));
        }

        Ok(parse_candidates(&String::from_utf8_lossy(&output.stdout)))
    }
}

/// `yt-dlp --dump-json` writes one JSON object per line; skip anything else.
fn parse_candidates(stdout: &str) -> Vec<Candidate> {
    stdout
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn friendly_error(stderr: &str) -> String {
    let last = stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.trim_start_matches("ERROR: ").trim());

    match last {
        Some(reason) if !reason.is_empty() && retry::is_bot_check(reason) => {
            "YouTube asked to confirm you're not a bot. Wait a moment and try again.".to_owned()
        }
        Some(reason) if !reason.is_empty() => {
            format!("YouTube search failed: {reason}")
        }
        _ => "YouTube search failed. Check your internet connection and try again.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_settings_providers() {
        for name in ["", "youtube", "youtube-music", "YouTube Music"] {
            assert_eq!(SearchSource::parse(name), Ok(SearchSource::YouTube));
        }
        assert_eq!(
            SearchSource::parse("soundcloud"),
            Ok(SearchSource::SoundCloud)
        );
        assert!(SearchSource::parse("bandcamp").is_err());
        assert!(SearchSource::parse("piped").is_err());
        assert!(SearchSource::parse("something-else").is_err());
    }

    #[test]
    fn parses_json_lines_only() {
        let stdout = concat!(
            r#"{"id":"a","title":"One","duration":100}"#,
            "\n",
            "not json\n",
            r#"{"id":"b","title":"Two","duration":200.5}"#,
            "\n",
        );
        let candidates = parse_candidates(stdout);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[1].seconds(), Some(201));
    }

    #[test]
    fn keeps_a_useful_error_line() {
        let message = friendly_error("[youtube] blah\nERROR: Video unavailable\n");
        assert_eq!(message, "YouTube search failed: Video unavailable");

        let bot = friendly_error(
            "ERROR: [youtube] abc: Sign in to confirm you're not a bot. https://example.com",
        );
        assert_eq!(
            bot,
            "YouTube asked to confirm you're not a bot. Wait a moment and try again."
        );
    }

    /// Hits the network. Run with `cargo test live_search -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "hits YouTube"]
    async fn live_search_finds_a_known_track() {
        use crate::matcher::best_match;
        use crate::protocol::{LinkKind, SongMeta};

        let source = YtDlp::locate().expect("yt-dlp is available");
        let song = SongMeta {
            url: "https://open.spotify.com/track/39lSeqnyjZJejRuaREfyLL".to_owned(),
            id: "39lSeqnyjZJejRuaREfyLL".to_owned(),
            title: "Hungry Like the Wolf - 2009 Remaster".to_owned(),
            artist: "Duran Duran".to_owned(),
            artists: vec!["Duran Duran".to_owned()],
            album: String::new(),
            duration: 220,
            cover: None,
            year: 1982,
            explicit: false,
            track_number: 0,
            list_name: None,
            list_url: None,
            list_position: None,
            list_length: None,
            kind: LinkKind::Track,
        };

        let candidates = source
            .search_with_cancel(
                "Duran Duran Hungry Like the Wolf",
                5,
                SearchSource::YouTube,
                None,
            )
            .await
            .expect("search works");
        for candidate in &candidates {
            println!(
                "{:>4}  {:>4}s  {}  [{}]",
                crate::matcher::score(&song, candidate),
                candidate.seconds().unwrap_or(0),
                candidate.title,
                candidate.channel_name()
            );
        }

        let found = best_match(&song, &candidates).expect("a match");
        println!("picked: {} (score {})", found.candidate.title, found.score);
        assert!(found.candidate.seconds().unwrap_or(0).abs_diff(220) <= 15);
    }

    /// Resolve a real playlist, then match its first songs on YouTube.
    /// Run with `cargo test live_playlist -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "hits Spotify and YouTube"]
    async fn live_playlist_resolves_and_matches() {
        use crate::matcher::best_match;
        use crate::metadata::{EmbedProvider, MetadataProvider, parse_link};

        let provider = EmbedProvider::new().expect("metadata client");
        let link = parse_link("https://open.spotify.com/playlist/37i9dQZF1DX4UtSsGT1Sbe")
            .expect("playlist link");
        let resolved = provider.resolve(&link).await.expect("playlist resolves");
        println!(
            "playlist: {} ({} tracks)",
            resolved.name,
            resolved.songs.len()
        );

        let source = YtDlp::locate().expect("yt-dlp is available");
        let sample: Vec<_> = resolved.songs.iter().take(8).collect();
        assert!(!sample.is_empty(), "playlist should have songs");

        let mut matched = 0;
        for song in &sample {
            let query = format!("{} {}", song.artist, song.title);
            let candidates = source
                .search_with_cancel(&query, 5, SearchSource::YouTube, None)
                .await
                .unwrap_or_default();
            match best_match(song, &candidates) {
                Some(found) => {
                    let diff = found
                        .candidate
                        .seconds()
                        .unwrap_or(0)
                        .abs_diff(song.duration);
                    println!(
                        "  ok  {:>4}s diff={:>3}s  {} -> {}",
                        song.duration, diff, song.title, found.candidate.title
                    );
                    if diff <= 15 {
                        matched += 1;
                    }
                }
                None => println!("  miss  {} - {}", song.artist, song.title),
            }
        }

        println!("matched {matched}/{}", sample.len());
        assert!(
            matched * 10 >= sample.len() * 9,
            "matched {matched}/{}",
            sample.len()
        );
    }
}
