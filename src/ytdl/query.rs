use super::sidecar::{SidecarError, extract};

/// What a `/play`, `/queue` or `/insert` argument is: a link to play as it stands,
/// or text to look up.
#[derive(Debug, PartialEq)]
pub enum Query<'a> {
    Link(&'a str),
    Search(&'a str),
}

/// Only an `http`/`https` scheme is a link. `Url::parse` would call
/// `Queen: Bohemian Rhapsody` a URL with scheme `queen`, so the choice is made on the
/// scheme text instead.
pub fn classify(input: &str) -> Query<'_> {
    let trimmed = input.trim();

    let is_link = trimmed
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("http://"))
        || trimmed
            .get(..8)
            .is_some_and(|head| head.eq_ignore_ascii_case("https://"));

    if is_link {
        Query::Link(trimmed)
    } else {
        Query::Search(trimmed)
    }
}

/// A playable URL for `input`, or `None` when there is nothing to play.
///
/// A search runs one yt-dlp extract through the sidecar and reads the first entry's
/// `url` from the raw JSON: `YouTubeDlPlaylistOutput` would need `thumbnails`, which a
/// flat search extract does not carry.
pub async fn resolve(input: &str) -> Result<Option<String>, SidecarError> {
    match classify(input) {
        Query::Link(url) => Ok(Some(url.to_owned())),
        Query::Search(text) => {
            if text.is_empty() {
                return Ok(None);
            }

            let info = extract(&format!("ytsearch1:{text}"), true).await?;

            Ok(info
                .get("entries")
                .and_then(|entries| entries.as_array()?.first())
                .and_then(|entry| entry.get("url"))
                .and_then(|url| url.as_str())
                .map(str::to_owned))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, classify};

    #[test]
    fn links_are_links_and_everything_else_is_a_search() {
        assert_eq!(
            classify("https://youtu.be/x"),
            Query::Link("https://youtu.be/x")
        );
        assert_eq!(classify("http://a.b/c"), Query::Link("http://a.b/c"));

        // `Queen: Bohemian Rhapsody` parses as a URL with scheme `queen`, which is why
        // the choice is made on the scheme text and not on `Url::parse`.
        for search in [
            "den vau",
            "Queen: Bohemian Rhapsody",
            "file:///etc/passwd",
            "youtu.be/x",
        ] {
            assert_eq!(classify(search), Query::Search(search));
        }
    }

    #[test]
    fn the_input_is_trimmed() {
        assert_eq!(classify("  den vau  "), Query::Search("den vau"));
        assert_eq!(
            classify(" https://youtu.be/x "),
            Query::Link("https://youtu.be/x")
        );
    }
}
