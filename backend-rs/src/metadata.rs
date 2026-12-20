//! Public Spotify metadata, read from the embed player page.
//!
//! No credentials, no login. The embed page ships a `__NEXT_DATA__` JSON blob
//! with the entity we need. This is scraping, so it can break when Spotify
//! changes the page; the parser is kept small and easy to patch.
//!
//! Known limits:
//! - playlist embeds carry at most 100 tracks;
//! - per-track album and cover are not in the embed payload, so playlist tracks
//!   use the playlist cover and an empty album until a later enrichment pass.

use reqwest::header::{ACCEPT_LANGUAGE, HeaderValue};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::protocol::{LinkKind, SongMeta};
use crate::retry;

const BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const NEXT_START: &str = r#"<script id="__NEXT_DATA__" type="application/json">"#;
const NEXT_END: &str = "</script>";

/// A parsed Spotify link: kind plus the base62 id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotifyLink {
    pub kind: LinkKind,
    pub id: String,
}

impl SpotifyLink {
    pub fn url(&self) -> String {
        format!("https://open.spotify.com/{}/{}", self.kind.slug(), self.id)
    }
}

/// One link resolved into songs plus a display name for the collection.
#[derive(Debug)]
pub struct Resolved {
    pub name: String,
    pub cover: Option<String>,
    pub songs: Vec<SongMeta>,
}

/// Outcome of one embed request: only `Transient` failures get a retry.
enum FetchError {
    Transient(String),
    Permanent(String),
}

/// The seam between "where metadata comes from" and the engine.
///
/// Today the only implementation reads the public embed page. If an official
/// API provider is added later, it implements this trait and nothing else
/// changes.
pub trait MetadataProvider {
    async fn resolve(&self, link: &SpotifyLink) -> Result<Resolved, String>;
}

pub struct EmbedProvider {
    http: reqwest::Client,
}

impl EmbedProvider {
    pub fn new() -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .user_agent(BROWSER_UA)
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .map_err(|e| format!("Could not start the metadata client: {e}"))?;
        Ok(Self { http })
    }

    /// Shared client for other downloads (cover art), so we do not build one
    /// per track.
    pub fn client(&self) -> &reqwest::Client {
        &self.http
    }

    /// Fetch with a small retry/backoff for network hiccups and 5xx answers.
    async fn fetch(&self, link: &SpotifyLink) -> Result<EmbedEntity, String> {
        let mut attempt = 1;
        loop {
            match self.fetch_once(link).await {
                Ok(entity) => return Ok(entity),
                Err(FetchError::Permanent(message)) => return Err(message),
                Err(FetchError::Transient(message)) => {
                    if attempt >= retry::ATTEMPTS {
                        return Err(message);
                    }
                    tokio::time::sleep(retry::backoff(attempt)).await;
                    attempt += 1;
                }
            }
        }
    }

    async fn fetch_once(&self, link: &SpotifyLink) -> Result<EmbedEntity, FetchError> {
        let url = format!(
            "https://open.spotify.com/embed/{}/{}",
            link.kind.slug(),
            link.id
        );
        let response = self
            .http
            .get(&url)
            .header(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"))
            .send()
            .await
            .map_err(|error| {
                let message = if error.is_timeout() {
                    "Spotify took too long to respond. Please try again."
                } else {
                    "Could not reach Spotify. Check your internet connection and try again."
                };
                FetchError::Transient(message.to_owned())
            })?;

        match response.status().as_u16() {
            200 => {}
            404 => {
                return Err(FetchError::Permanent(
                    "That Spotify link could not be found. Check the link and try again."
                        .to_owned(),
                ));
            }
            408 => {
                return Err(FetchError::Transient(
                    "Spotify took too long to respond. Please try again.".to_owned(),
                ));
            }
            429 => {
                return Err(FetchError::Permanent(
                    "Spotify rate limit reached. Please wait a minute and try again.".to_owned(),
                ));
            }
            code if (500..600).contains(&code) => {
                return Err(FetchError::Transient(format!(
                    "Spotify returned an error ({code}). Please try again."
                )));
            }
            code => {
                return Err(FetchError::Permanent(format!(
                    "Spotify returned an error ({code}). Please try again."
                )));
            }
        }

        let html = response.text().await.map_err(|error| {
            FetchError::Transient(format!("Could not read the Spotify page: {error}"))
        })?;
        let json = extract_next_data(&html).ok_or_else(|| {
            FetchError::Transient("Spotify sent an unexpected page. Please try again.".to_owned())
        })?;
        let page: NextData = serde_json::from_str(json).map_err(|error| {
            FetchError::Transient(format!("Could not read the Spotify page: {error}"))
        })?;

        Ok(page.props.page_props.state.data.entity)
    }
}

impl MetadataProvider for EmbedProvider {
    async fn resolve(&self, link: &SpotifyLink) -> Result<Resolved, String> {
        let entity = self.fetch(link).await?;
        let songs = songs_from_entity(&entity, link);
        if songs.is_empty() {
            return Err("No tracks were found for this link.".to_owned());
        }

        let name = if entity.name.trim().is_empty() {
            link.url()
        } else {
            entity.name.clone()
        };

        Ok(Resolved {
            name,
            cover: entity.cover(),
            songs,
        })
    }
}

/// Pull the JSON blob out of the embed page.
fn extract_next_data(html: &str) -> Option<&str> {
    let start = html.find(NEXT_START)? + NEXT_START.len();
    let end = html[start..].find(NEXT_END)? + start;
    Some(&html[start..end])
}

/// `spotify:track:<id>` -> `<id>`.
fn uri_id(uri: &str) -> Option<&str> {
    let mut parts = uri.split(':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("spotify"), Some(_), Some(id)) if !id.is_empty() => Some(id),
        _ => None,
    }
}

fn first_artist(artists: &[String]) -> String {
    artists
        .first()
        .cloned()
        .unwrap_or_else(|| "Unknown artist".to_owned())
}

/// Album and playlist embeds join artists in one string. Split politely.
fn split_artists(text: &str) -> Vec<String> {
    text.split(',')
        .map(|name| {
            name.trim_matches(|c: char| {
                c.is_whitespace() || c == '\u{00a0}' || c == '\u{200b}' || c == '\u{2060}'
            })
            .to_owned()
        })
        .filter(|name| !name.is_empty())
        .collect()
}

fn item_artists(item: &EmbedTrack) -> Vec<String> {
    if !item.artists.is_empty() {
        return item.artists.iter().map(|a| a.name.clone()).collect();
    }
    split_artists(item.subtitle.as_deref().unwrap_or_default())
}

fn item_kind(item: &EmbedTrack) -> LinkKind {
    if item.uri.starts_with("spotify:episode:") || item.entity_type.as_deref() == Some("episode") {
        LinkKind::Episode
    } else {
        LinkKind::Track
    }
}

fn best_image(images: &[Image]) -> Option<String> {
    images
        .iter()
        .max_by_key(|image| {
            let width = u64::from(image.max_width.or(image.width).unwrap_or(0));
            let height = u64::from(image.max_height.or(image.height).unwrap_or(0));
            width * height
        })
        .map(|image| image.url.clone())
}

#[allow(clippy::too_many_arguments)]
fn song_base(
    id: &str,
    kind: LinkKind,
    title: String,
    artists: Vec<String>,
    album: String,
    duration_ms: u64,
    cover: Option<String>,
    year: i32,
    explicit: bool,
    track_number: u32,
) -> SongMeta {
    let artist = first_artist(&artists);
    SongMeta {
        url: format!("https://open.spotify.com/{}/{}", kind.slug(), id),
        id: id.to_owned(),
        title,
        artist,
        artists,
        album,
        duration: duration_ms / 1000,
        cover,
        year,
        explicit,
        track_number,
        list_name: None,
        list_url: None,
        list_position: None,
        list_length: None,
        kind,
    }
}

fn song_from_entity(entity: &EmbedEntity, link: &SpotifyLink) -> SongMeta {
    let artists = entity.artists.iter().map(|a| a.name.clone()).collect();
    let kind = if link.kind == LinkKind::Episode {
        LinkKind::Episode
    } else {
        LinkKind::Track
    };
    song_base(
        &link.id,
        kind,
        entity.name.clone(),
        artists,
        String::new(),
        entity.duration.unwrap_or(0),
        entity.cover(),
        entity.year(),
        entity.is_explicit,
        0,
    )
}

fn song_from_item(item: &EmbedTrack, entity: &EmbedEntity, position: u32) -> Option<SongMeta> {
    let id = uri_id(&item.uri)?;
    Some(song_base(
        id,
        item_kind(item),
        item.title.clone(),
        item_artists(item),
        String::new(),
        item.duration,
        entity.cover(),
        entity.year(),
        item.is_explicit,
        position,
    ))
}

fn songs_from_entity(entity: &EmbedEntity, link: &SpotifyLink) -> Vec<SongMeta> {
    if matches!(link.kind, LinkKind::Track | LinkKind::Episode) {
        return vec![song_from_entity(entity, link)];
    }

    let total = entity.track_list.len() as u32;
    entity
        .track_list
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let position = index as u32 + 1;
            let mut song = song_from_item(item, entity, position)?;
            match link.kind {
                LinkKind::Album => {
                    // Album embeds do not include the album on each item.
                    song.album = entity.name.clone();
                    song.list_name = Some(entity.name.clone());
                    song.list_url = Some(link.url());
                    song.list_position = Some(position);
                    song.list_length = Some(total);
                }
                LinkKind::Playlist => {
                    // Per-track album is not in the embed payload.
                    song.list_name = Some(entity.name.clone());
                    song.list_url = Some(link.url());
                    song.list_position = Some(position);
                    song.list_length = Some(total);
                }
                LinkKind::Artist => {
                    // Top tracks are a flat list, not an album.
                    song.track_number = 0;
                }
                LinkKind::Track | LinkKind::Episode | LinkKind::Link => {}
            }
            Some(song)
        })
        .collect()
}

// --------------------------------------------------------------------------
// Wire shapes for the embed page
// --------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct NextData {
    props: Props,
}

#[derive(Debug, Deserialize)]
struct Props {
    #[serde(rename = "pageProps")]
    page_props: PageProps,
}

#[derive(Debug, Deserialize)]
struct PageProps {
    state: State,
}

#[derive(Debug, Deserialize)]
struct State {
    data: Data,
}

#[derive(Debug, Deserialize)]
struct Data {
    entity: EmbedEntity,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbedEntity {
    #[serde(default)]
    name: String,
    #[serde(default)]
    artists: Vec<EmbedArtist>,
    #[serde(default)]
    release_date: Option<Value>,
    #[serde(default)]
    duration: Option<u64>,
    #[serde(default)]
    is_explicit: bool,
    #[serde(default)]
    track_list: Vec<EmbedTrack>,
    #[serde(default)]
    visual_identity: Option<VisualIdentity>,
    #[serde(default)]
    cover_art: Option<CoverArt>,
}

impl EmbedEntity {
    fn year(&self) -> i32 {
        let Some(value) = &self.release_date else {
            return 0;
        };
        let text = value
            .get("isoString")
            .and_then(Value::as_str)
            .or_else(|| value.as_str());
        text.and_then(|text| text.get(0..4))
            .and_then(|year| year.parse().ok())
            .unwrap_or(0)
    }

    fn cover(&self) -> Option<String> {
        self.visual_identity
            .as_ref()
            .and_then(|identity| best_image(&identity.image))
            .or_else(|| {
                self.cover_art
                    .as_ref()
                    .and_then(|cover| best_image(&cover.sources))
            })
    }
}

#[derive(Debug, Deserialize)]
struct EmbedArtist {
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EmbedTrack {
    #[serde(default)]
    uri: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    duration: u64,
    #[serde(default)]
    is_explicit: bool,
    #[serde(default)]
    artists: Vec<EmbedArtist>,
    #[serde(default)]
    entity_type: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisualIdentity {
    #[serde(default)]
    image: Vec<Image>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverArt {
    #[serde(default)]
    sources: Vec<Image>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    url: String,
    #[serde(default)]
    max_width: Option<u32>,
    #[serde(default)]
    max_height: Option<u32>,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

// --------------------------------------------------------------------------
// Link parsing
// --------------------------------------------------------------------------

pub fn parse_link(raw: &str) -> Option<SpotifyLink> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    if let Some(rest) = raw.strip_prefix("spotify:") {
        let mut parts = rest.split(':');
        let kind = LinkKind::from_slug(parts.next()?)?;
        let id = parts.next()?.split('?').next()?;
        return make_link(kind, id);
    }

    if !(raw.starts_with("http://") || raw.starts_with("https://")) {
        return None;
    }

    let parsed = Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    if !matches!(
        host,
        "open.spotify.com" | "spotify.com" | "play.spotify.com" | "embed.spotify.com"
    ) {
        return None;
    }

    let segments: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    for (index, segment) in segments.iter().enumerate() {
        if let Some(kind) = LinkKind::from_slug(segment) {
            let id = segments.get(index + 1)?;
            return make_link(kind, id);
        }
    }
    None
}

fn make_link(kind: LinkKind, id: &str) -> Option<SpotifyLink> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(SpotifyLink {
        kind,
        id: id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_web_links() {
        let track =
            parse_link("https://open.spotify.com/track/5IhwGCJ4lUwhc6sqsLh3kG?si=abc").unwrap();
        assert_eq!(track.kind, LinkKind::Track);
        assert_eq!(track.id, "5IhwGCJ4lUwhc6sqsLh3kG");

        let album =
            parse_link("https://open.spotify.com/intl-de/album/4aawyAB9vmqN3uQ7FjRGTy").unwrap();
        assert_eq!(album.kind, LinkKind::Album);
        assert_eq!(album.id, "4aawyAB9vmqN3uQ7FjRGTy");

        let playlist =
            parse_link("https://open.spotify.com/playlist/37i9dQZF1DX4UtSsGT1Sbe").unwrap();
        assert_eq!(playlist.kind, LinkKind::Playlist);
    }

    #[test]
    fn parses_spotify_uris() {
        let link = parse_link("spotify:artist:0lZoBs4Pzo7R89JM9lxwoT").unwrap();
        assert_eq!(link.kind, LinkKind::Artist);
        assert_eq!(link.id, "0lZoBs4Pzo7R89JM9lxwoT");
    }

    #[test]
    fn rejects_other_links() {
        assert!(parse_link("https://example.com/track/abc").is_none());
        assert!(parse_link("not a link").is_none());
        assert!(parse_link("https://open.spotify.com/track/").is_none());
    }

    #[test]
    fn splits_artist_subtitles() {
        assert_eq!(
            split_artists("Pitbull, Sensato"),
            vec!["Pitbull", "Sensato"]
        );
        assert_eq!(split_artists("Duran Duran"), vec!["Duran Duran"]);
    }

    #[test]
    fn reads_year_from_release_date() {
        let entity = EmbedEntity {
            name: String::new(),
            artists: Vec::new(),
            release_date: Some(serde_json::json!({ "isoString": "1982-05-10T00:00:00Z" })),
            duration: None,
            is_explicit: false,
            track_list: Vec::new(),
            visual_identity: None,
            cover_art: None,
        };
        assert_eq!(entity.year(), 1982);
    }
}
