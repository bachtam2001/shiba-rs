//! Where the songs of a round come from.
//!
//! A game lists its songs from one [`Source`]: a playlist, read entry by entry, or search
//! text, auto-explored on YouTube. [`resolve_source`] turns whatever a player typed into
//! one: a link, the name of a genre this server saved with `/guess genre add`, or plain
//! search text. Genres are therefore not fixed playlists -- each server keeps its own.

use crate::ytdl::query::{Query, classify};
use std::collections::BTreeMap;

/// How many results a search source lists. A game needs a handful of songs, and the
/// sidecar's cost grows with the count.
pub const SEARCH_ENTRIES: u32 = 50;

/// A result shorter than this has no clip worth guessing.
pub const MIN_SECS: f64 = 60.0;

/// A result longer than this is a mix or a full album, not a song to clip.
pub const MAX_SECS: f64 = 600.0;

/// What a game lists its songs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A YouTube playlist, read entry by entry.
    Playlist(String),
    /// Search text, auto-explored with [`search_query`].
    Search(String),
}

/// What the sidecar is asked for a search source: the text, with the count the game lists
/// and a trailing `songs` so `vpop` does not come back as a channel.
pub fn search_query(text: &str) -> String {
    format!("ytsearch{SEARCH_ENTRIES}:{text} songs")
}

/// Whether a result's length is one a round can use. An unknown duration is kept: a flat
/// entry sometimes has none, and dropping the song for that would lose it for nothing.
pub fn guessable(duration: Option<f64>) -> bool {
    duration.is_none_or(|secs| secs.is_finite() && (MIN_SECS..=MAX_SECS).contains(&secs))
}

/// `arg` as a source: a link, a genre name this server saved, or search text.
pub fn resolve_source(arg: &str, genres: &BTreeMap<String, String>) -> Source {
    let typed = arg.trim();

    if let Query::Link(link) = classify(typed) {
        return Source::Playlist(link.to_owned());
    }

    if let Some(stored) = saved(typed, genres) {
        return from_stored(stored);
    }

    Source::Search(typed.to_owned())
}

/// This server's genre of that name. The names are compared lower-cased, so a player
/// typing `VPOP` finds the genre saved as `vpop`.
fn saved<'a>(arg: &str, genres: &'a BTreeMap<String, String>) -> Option<&'a str> {
    let wanted = arg.to_lowercase();

    genres
        .iter()
        .find(|(name, _)| name.to_lowercase() == wanted)
        .map(|(_, source)| source.as_str())
}

/// A stored genre value is a link or search text, so it is read the same way.
fn from_stored(stored: &str) -> Source {
    match classify(stored) {
        Query::Link(link) => Source::Playlist(link.to_owned()),
        Query::Search(text) => Source::Search(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn genres() -> BTreeMap<String, String> {
        BTreeMap::from([
            (
                "vpop".to_owned(),
                "https://www.youtube.com/playlist?list=PLvpop".to_owned(),
            ),
            ("nhạc trẻ".to_owned(), "nhac tre viet nam".to_owned()),
        ])
    }

    #[test]
    fn a_link_is_a_playlist_and_anything_else_is_search_text() {
        assert_eq!(
            resolve_source("https://www.youtube.com/playlist?list=PLx", &genres()),
            Source::Playlist("https://www.youtube.com/playlist?list=PLx".to_owned())
        );
        assert_eq!(
            resolve_source("Queen: Bohemian Rhapsody", &genres()),
            Source::Search("Queen: Bohemian Rhapsody".to_owned())
        );
        assert_eq!(
            resolve_source("  den vau  ", &genres()),
            Source::Search("den vau".to_owned()),
            "the argument is trimmed"
        );
    }

    #[test]
    fn a_saved_genre_name_resolves_to_what_the_server_stored() {
        assert_eq!(
            resolve_source("vpop", &genres()),
            Source::Playlist("https://www.youtube.com/playlist?list=PLvpop".to_owned()),
            "a stored link is a playlist"
        );
        assert_eq!(
            resolve_source("Nhạc Trẻ", &genres()),
            Source::Search("nhac tre viet nam".to_owned()),
            "a stored search text is searched, and the name is case-insensitive"
        );
        assert_eq!(
            resolve_source("unknown", &genres()),
            Source::Search("unknown".to_owned())
        );
    }

    #[test]
    fn a_search_is_asked_for_by_the_count_and_text() {
        assert_eq!(search_query("vpop"), "ytsearch50:vpop songs");
    }

    #[test]
    fn only_results_of_a_guessable_length_are_kept() {
        assert!(guessable(Some(90.0)));
        assert!(!guessable(Some(59.0)), "under a minute has nothing to clip");
        assert!(!guessable(Some(601.0)), "over ten minutes is a mix");
        assert!(guessable(Some(60.0)), "the bounds are inclusive");
        assert!(guessable(Some(600.0)));
        assert!(guessable(None), "an unknown length is kept");
    }
}
