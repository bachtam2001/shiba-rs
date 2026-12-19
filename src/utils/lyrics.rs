//! The lyrics lookup: the query is cleaned first, and the answer is cut into pieces
//! Discord will accept.
//!
//! Source is [lrclib](https://lrclib.net), which needs no key.

use crate::utils::get_http_client;
use serde_json::Value;
use std::time::Duration;

/// The lrclib search endpoint.
const SEARCH_URL: &str = "https://lrclib.net/api/search";

/// lrclib asks for a real user agent, so a bare reqwest client is refused.
const USER_AGENT: &str = "shiba-rs";

/// Ceiling on a whole lyrics lookup. The response is small, so ten seconds is plenty.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The longest lyrics a Discord embed description takes.
pub const EMBED_LIMIT: usize = 4096;

/// Strip the decorations a video title carries around the song name, so what is left can
/// be searched for: bracketed parts (`(Official MV)`, `[Lyrics]`, `(Live)`), a `ft.`/
/// `feat.` clause, and the `artist | title` shape of a channel upload.
///
/// The whitespace is collapsed first, so the result is one line and can be handed
/// straight to a search.
pub fn clean_title(title: &str) -> String {
    // One space between words, none at either end: every later cut is a byte offset into
    // this text.
    let flat = drop_brackets(title)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    // The last `|` separates the channel from the upload, and the song is after it.
    let after_pipe = match flat.rfind('|') {
        Some(index) => &flat[index + 1..],
        None => flat.as_str(),
    };

    match feature_start(after_pipe) {
        Some(index) => &after_pipe[..index],
        None => after_pipe,
    }
    .trim()
    .to_owned()
}

/// Drop every `[..]` and `(..)` span, brackets included. An unbalanced bracket drops
/// what is left of the title after it, which beats searching for a stray `(`.
///
/// Shared with [`crate::game::matching`], which normalizes a guess the same way.
pub(crate) fn drop_brackets(title: &str) -> String {
    let mut kept = String::with_capacity(title.len());
    // What kind of span is open, so its closing half is dropped too.
    let mut open: Option<char> = None;

    for ch in title.chars() {
        match open {
            Some(opening) if ch == closing_of(opening) => open = None,
            Some(_) => {}
            None => match ch {
                '(' | '[' => open = Some(ch),
                _ => kept.push(ch),
            },
        }
    }

    kept
}

const fn closing_of(open: char) -> char {
    match open {
        '(' => ')',
        _ => ']',
    }
}

/// Where a `ft.` / `feat.` clause starts: the byte offset of the first such word, which
/// begins a word of its own. Everything from there on is a credit, not part of the song's
/// name. The text is expected to be collapsed, so every word is followed by one space.
///
/// Shared with [`crate::game::matching`], which cuts a `ft.` clause off a title too.
pub(crate) fn feature_start(text: &str) -> Option<usize> {
    let mut offset = 0;

    for word in text.split(' ') {
        let lowered = word.to_lowercase();
        if lowered == "ft." || lowered == "feat." {
            return Some(offset);
        }

        offset += word.len() + 1;
    }

    None
}

/// Cut lyrics into pieces of at most `max` characters, on line breaks where possible.
///
/// A line that is longer than `max` on its own is cut mid-line, because no line break can
/// help: it becomes its own pieces. Otherwise the pieces rejoin with `\n` to the input,
/// so nothing is lost and no word is broken in half.
pub fn split_lyrics(text: &str, max: usize) -> Vec<String> {
    let mut pieces: Vec<String> = Vec::new();
    // The piece being filled. `started` tells an empty line already taken apart from
    // nothing taken yet, so a break at the very start of the lyrics survives.
    let mut current = String::new();
    let mut started = false;

    for line in text.split('\n') {
        if line.chars().count() > max {
            if started {
                pieces.push(std::mem::take(&mut current));
                started = false;
            }

            let letters: Vec<char> = line.chars().collect();
            for chunk in letters.chunks(max.max(1)) {
                pieces.push(chunk.iter().collect::<String>());
            }
            continue;
        }

        let fits = !started || current.chars().count() + 1 + line.chars().count() <= max;

        if !fits {
            pieces.push(std::mem::take(&mut current));
            started = false;
        }

        if started {
            current.push('\n');
        }
        current.push_str(line);
        started = true;
    }

    if started && !current.is_empty() {
        pieces.push(current);
    }

    pieces
}

/// The first lrclib result for `query` that has words in it, as the track name and the
/// plain lyrics. `Ok(None)` when the search answers without any.
pub async fn search(query: &str) -> Result<Option<(String, String)>, reqwest::Error> {
    if let Some(found) = search_once(query).await? {
        return Ok(Some(found));
    }
    // lrclib matches accented text poorly: `Chúng Ta Của Tương Lai` finds nothing while
    // `Chung Ta Cua Tuong Lai` finds 11 songs (measured 2026-12-19). Retry without accents.
    let plain = deunicode::deunicode(query);
    if plain == query {
        return Ok(None);
    }
    search_once(&plain).await
}

async fn search_once(query: &str) -> Result<Option<(String, String)>, reqwest::Error> {
    let body: Value = get_http_client()
        .get(SEARCH_URL)
        .query(&[("q", query)])
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await?
        // A status is not a body: without this an empty search would read as bad JSON.
        .error_for_status()?
        .json()
        .await?;

    let Some(results) = body.as_array() else {
        tracing::warn!(query, "the lrclib answer was not a list");
        return Ok(None);
    };

    for result in results {
        let lyrics = result
            .get("plainLyrics")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|lyrics| !lyrics.is_empty());

        if let Some(lyrics) = lyrics {
            let name = ["trackName", "name"]
                .iter()
                .filter_map(|field| result.get(*field).and_then(Value::as_str))
                .map(str::trim)
                .find(|name| !name.is_empty())
                .unwrap_or(query)
                .to_owned();

            return Ok(Some((name, lyrics.to_owned())));
        }
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A YouTube title carries the artist, the channel and the kind of upload around the
    /// song name; none of that belongs in the search.
    #[test]
    fn clean_title_drops_the_decorations() {
        assert_eq!(
            clean_title("Sơn Tùng M-TP | Chúng Ta Của Tương Lai (Official MV)"),
            "Chúng Ta Của Tương Lai"
        );
        assert_eq!(clean_title("Song ft. X [Lyrics]"), "Song");
        assert_eq!(clean_title("Song feat. X (Official Video)"), "Song");
        assert_eq!(clean_title("Song FT. X"), "Song");
        assert_eq!(clean_title("Song    ft.   X"), "Song");
        assert_eq!(clean_title("Artist | Song [Live] ft. X"), "Song");
        assert_eq!(clean_title("Bohemian Rhapsody"), "Bohemian Rhapsody");
        assert_eq!(clean_title("   "), "");
    }

    /// Every piece fits the limit it was asked for, and cutting only ever happens on a
    /// line break, so the pieces put the lyrics back together.
    #[test]
    fn split_lyrics_keeps_every_piece_inside_the_limit() {
        let lyrics = (1..=500)
            .map(|line| format!("dòng số {line}"))
            .collect::<Vec<_>>()
            .join("\n");

        let pieces = split_lyrics(&lyrics, 4096);

        assert!(pieces.len() > 1, "{len} pieces", len = pieces.len());
        for piece in &pieces {
            assert!(
                piece.chars().count() <= 4096,
                "a piece is {} characters",
                piece.chars().count()
            );
        }
        assert_eq!(pieces.join("\n"), lyrics);
    }

    /// One line longer than the limit cannot be kept whole: it is cut mid-line, and no
    /// piece is over the limit.
    #[test]
    fn split_lyrics_cuts_a_line_that_is_too_long() {
        let lyrics = "x".repeat(10_000);

        let pieces = split_lyrics(&lyrics, 4096);

        assert_eq!(pieces.len(), 3, "{len} pieces", len = pieces.len());
        for piece in &pieces {
            assert!(
                piece.chars().count() <= 4096,
                "a piece is {} characters",
                piece.chars().count()
            );
        }
        assert_eq!(pieces.concat(), lyrics);
    }

    /// A limit of zero or less would loop forever, so every line is one piece.
    #[test]
    fn split_lyrics_of_nothing_is_nothing() {
        assert!(split_lyrics("", 4096).is_empty());
    }

    /// The real lookup: a song everybody knows comes back with words.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn finds_lyrics_for_a_well_known_song() {
        let (name, lyrics) = search("Bohemian Rhapsody")
            .await
            .expect("lrclib answered")
            .expect("a result should exist");

        assert!(name.contains("Bohemian"), "the result is named `{name}`");
        assert!(lyrics.contains("fantasy"), "the lyrics are `{lyrics}`");
    }

    /// An accented Vietnamese title finds nothing on lrclib as typed; the retry without
    /// accents must find it.
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn finds_lyrics_for_an_accented_vietnamese_title() {
        let found = search("Nơi Này Có Anh").await.expect("lrclib answered");
        assert!(found.is_some_and(|(_, lyrics)| !lyrics.is_empty()));
    }
}
