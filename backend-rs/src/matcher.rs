//! Picking the best YouTube result for a Spotify track.
//!
//! The scoring is pure logic, so it is easy to test. Duration is the strongest
//! signal, then title words and the artist; known junk (`live`, `cover`, ...)
//! is penalized unless the Spotify title asks for it.

use std::collections::HashSet;

use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::protocol::SongMeta;

/// One result from `yt-dlp --dump-json`.
#[derive(Debug, Clone, Deserialize)]
pub struct Candidate {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub duration: Option<f64>,
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub uploader: Option<String>,
    #[serde(default)]
    pub is_live: bool,
    #[serde(default)]
    pub live_status: Option<String>,
    #[serde(default)]
    pub webpage_url: Option<String>,
}

impl Candidate {
    pub fn channel_name(&self) -> &str {
        self.channel
            .as_deref()
            .or(self.uploader.as_deref())
            .unwrap_or("")
    }

    /// Whole seconds, rounded.
    pub fn seconds(&self) -> Option<u64> {
        self.duration.map(|value| value.round() as u64)
    }

    pub fn url(&self) -> String {
        self.webpage_url
            .clone()
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={}", self.id))
    }
}

/// A candidate that scored high enough to download.
#[derive(Debug, Clone)]
pub struct Match {
    pub candidate: Candidate,
    pub score: i32,
}

/// Words that YouTube adds to titles but that carry no meaning for matching.
const NOISE: &[&str] = &[
    "official",
    "video",
    "audio",
    "lyric",
    "lyrics",
    "hd",
    "hq",
    "4k",
    "8k",
    "visualizer",
    "remaster",
    "remastered",
    "mv",
];

/// Words that usually mean the result is not the album version.
const BAD: &[&str] = &[
    "live",
    "cover",
    "remix",
    "instrumental",
    "karaoke",
    "nightcore",
    "reaction",
    "tutorial",
    "slowed",
    "reverb",
    "sped",
    "8d",
    "ai",
    "mashup",
    "medley",
    "parody",
];

/// Below this, we would rather report "no match" than download the wrong song.
pub const MIN_SCORE: i32 = 300;

/// A result this far from the Spotify duration is almost certainly wrong.
pub const MAX_DURATION_DIFF: u64 = 60;

/// Score one candidate. Higher is better; negative is clearly wrong.
pub fn score(song: &SongMeta, candidate: &Candidate) -> i32 {
    let want = token_set(&song.title);
    let got = token_set(&candidate.title);

    let mut score = 0;

    if song.duration > 0 {
        match candidate.seconds() {
            Some(seconds) => {
                let diff = seconds.abs_diff(song.duration) as i32;
                score += match diff {
                    0..=2 => 400,
                    3..=5 => 350,
                    6..=10 => 250,
                    11..=20 => 100,
                    21..=40 => 0,
                    _ => -200,
                };
            }
            None => score -= 50,
        }
    }

    if !want.is_empty() {
        let hits = want.intersection(&got).count();
        score += (hits as i32 * 350) / want.len() as i32;
    }

    score += artist_score(song, candidate, &got);

    for bad in BAD {
        if got.contains(*bad) && !want.contains(*bad) {
            score -= 120;
        }
    }

    if candidate.is_live || candidate.live_status.as_deref() == Some("is_live") {
        score -= 300;
    }

    score
}

/// Pick the best candidate, or `None` when nothing is close enough.
pub fn best_match(song: &SongMeta, candidates: &[Candidate]) -> Option<Match> {
    let want = token_set(&song.title);
    if want.is_empty() {
        return None;
    }

    let mut best: Option<Match> = None;
    for candidate in candidates {
        if candidate.is_live {
            continue;
        }

        // Ignore candidates whose runtime is nowhere near the Spotify track.
        if song.duration > 0
            && let Some(seconds) = candidate.seconds()
            && seconds.abs_diff(song.duration) > MAX_DURATION_DIFF
        {
            continue;
        }

        // The title must share at least half of the meaningful words.
        let got = token_set(&candidate.title);
        let hits = want.intersection(&got).count();
        if hits * 2 < want.len() {
            continue;
        }

        let candidate_score = score(song, candidate);
        if candidate_score >= MIN_SCORE
            && best
                .as_ref()
                .is_none_or(|current| candidate_score > current.score)
        {
            best = Some(Match {
                candidate: candidate.clone(),
                score: candidate_score,
            });
        }
    }

    best
}

fn artist_score(song: &SongMeta, candidate: &Candidate, got: &HashSet<String>) -> i32 {
    let artist = token_set(&song.artist);
    if artist.is_empty() {
        return 0;
    }

    let channel = token_set(candidate.channel_name());
    let in_title = artist.iter().all(|token| got.contains(token));
    let in_channel = artist.iter().all(|token| channel.contains(token));

    let mut score = if in_title || in_channel { 200 } else { 0 };

    // An exact artist channel is a little stronger than a random upload.
    let artist_phrase = fold(&song.artist);
    let channel_phrase = fold(candidate.channel_name());
    if !artist_phrase.is_empty() && channel_phrase.contains(&artist_phrase) {
        score += 50;
    }

    score
}

/// Lowercase, strip accents and apostrophes, then split into meaningful words.
fn token_set(text: &str) -> HashSet<String> {
    fold(text)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty() && !NOISE.contains(token))
        .map(str::to_owned)
        .collect()
}

fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c) && *c != '\'' && *c != '\u{2019}')
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::LinkKind;

    fn song(title: &str, artist: &str, duration: u64) -> SongMeta {
        SongMeta {
            url: "https://open.spotify.com/track/test".to_owned(),
            id: "test".to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            artists: vec![artist.to_owned()],
            album: String::new(),
            duration,
            cover: None,
            year: 0,
            explicit: false,
            track_number: 0,
            list_name: None,
            list_url: None,
            list_position: None,
            list_length: None,
            kind: LinkKind::Track,
        }
    }

    fn candidate(id: &str, title: &str, duration: f64, channel: &str) -> Candidate {
        Candidate {
            id: id.to_owned(),
            title: title.to_owned(),
            duration: Some(duration),
            channel: Some(channel.to_owned()),
            uploader: None,
            is_live: false,
            live_status: None,
            webpage_url: None,
        }
    }

    #[test]
    fn strips_youtube_noise_words() {
        let tokens = token_set("Duran Duran - Hungry Like the Wolf (Official Music Video)");
        assert!(tokens.contains("duran"));
        assert!(tokens.contains("hungry"));
        assert!(tokens.contains("wolf"));
        assert!(!tokens.contains("official"));
        assert!(!tokens.contains("video"));
    }

    #[test]
    fn strips_accents_and_apostrophes() {
        let tokens = token_set("Beyoncé - Don't Hurt Yourself");
        assert!(tokens.contains("beyonce"));
        assert!(tokens.contains("dont"));
    }

    #[test]
    fn prefers_the_closest_duration() {
        let song = song("Hungry Like the Wolf", "Duran Duran", 220);
        let candidates = vec![
            candidate(
                "far",
                "Duran Duran - Hungry Like the Wolf",
                260.0,
                "Duran Duran",
            ),
            candidate(
                "close",
                "Duran Duran - Hungry Like the Wolf",
                222.0,
                "Duran Duran",
            ),
        ];
        let found = best_match(&song, &candidates).expect("a match");
        assert_eq!(found.candidate.id, "close");
    }

    #[test]
    fn penalizes_live_versions() {
        let song = song("Hungry Like the Wolf", "Duran Duran", 220);
        let candidates = vec![
            candidate(
                "live",
                "Duran Duran - Hungry Like the Wolf (Live)",
                221.0,
                "Duran Duran",
            ),
            candidate(
                "studio",
                "Duran Duran - Hungry Like the Wolf",
                222.0,
                "Duran Duran",
            ),
        ];
        let found = best_match(&song, &candidates).expect("a match");
        assert_eq!(found.candidate.id, "studio");
        assert!(score(&song, &candidates[1]) > score(&song, &candidates[0]));
    }

    #[test]
    fn keeps_remixes_when_spotify_asks_for_one() {
        let song = song("Song (Remix)", "Artist", 200);
        let candidates = vec![candidate("remix", "Artist - Song (Remix)", 200.0, "Artist")];
        let found = best_match(&song, &candidates).expect("a match");
        assert_eq!(found.candidate.id, "remix");
    }

    #[test]
    fn rejects_a_different_song() {
        let song = song("Hungry Like the Wolf", "Duran Duran", 220);
        let candidates = vec![candidate(
            "wrong",
            "Completely Different Song",
            220.0,
            "Some Channel",
        )];
        assert!(best_match(&song, &candidates).is_none());
    }

    #[test]
    fn rejects_a_runtime_far_from_spotify() {
        let song = song("Hungry Like the Wolf", "Duran Duran", 300);
        let candidates = vec![candidate(
            "short",
            "Duran Duran - Hungry Like the Wolf",
            180.0,
            "Duran Duran",
        )];
        assert!(best_match(&song, &candidates).is_none());
    }

    #[test]
    fn ignores_livestreams() {
        let song = song("Hungry Like the Wolf", "Duran Duran", 220);
        let mut stream = candidate(
            "stream",
            "Duran Duran - Hungry Like the Wolf",
            220.0,
            "Duran Duran",
        );
        stream.is_live = true;
        assert!(best_match(&song, &[stream]).is_none());
    }
}
