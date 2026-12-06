//! Audio tags and cover art for downloaded files.
//!
//! `lofty` handles the format differences; this module only knows our song
//! metadata. Writing a tag should never make a download fail because of a
//! missing cover, so art is passed in already fetched (or `None`).

use std::path::Path;

use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag};

use crate::protocol::SongMeta;

/// Write title/artist/album/year/track number and, if available, the cover.
pub fn write(path: &Path, song: &SongMeta, cover: Option<Vec<u8>>) -> Result<(), String> {
    let mut tagged = lofty::read_from_path(path)
        .map_err(|error| format!("Could not open the audio file: {error}"))?;

    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag_mut().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }

    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| "The audio file has no writable tag.".to_owned())?;

    tag.set_title(song.title.clone());
    let artist = if song.artists.is_empty() {
        song.artist.clone()
    } else {
        song.artists.join(", ")
    };
    tag.set_artist(artist);
    if !song.album.is_empty() {
        tag.set_album(song.album.clone());
    }
    if song.year > 0 {
        // ID3v2.4 has no TYER frame; RecordingDate writes TDRC, which every
        // player (and ffprobe) reads back as the year.
        tag.insert_text(ItemKey::RecordingDate, song.year.to_string());
    }
    // In a playlist the position is the list order, not the album track
    // number. Album tracks are the only ones where the position is the album
    // number (and only they carry an album name).
    if song.track_number > 0 && !song.album.is_empty() {
        tag.set_track(song.track_number);
    }

    if let Some(bytes) = cover {
        let mime = mime_type(&bytes);
        tag.push_picture(
            Picture::unchecked(bytes)
                .pic_type(PictureType::CoverFront)
                .mime_type(mime)
                .build(),
        );
    }

    tagged
        .save_to_path(path, WriteOptions::default())
        .map_err(|error| format!("Could not save the tags: {error}"))
}

/// Spotify covers are JPEG today, but check the magic bytes rather than trust
/// a URL suffix.
fn mime_type(bytes: &[u8]) -> MimeType {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        MimeType::Png
    } else {
        MimeType::Jpeg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_the_cover_format_from_bytes() {
        assert_eq!(mime_type(b"\x89PNG\r\n\x1a\nrest"), MimeType::Png);
        assert_eq!(mime_type(b"\xff\xd8\xffrest"), MimeType::Jpeg);
    }
}
