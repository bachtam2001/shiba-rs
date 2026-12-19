//! Matching a typed guess against a song.
//!
//! A guess is typed however the player feels like typing it -- with or without Vietnamese
//! accents, with the `(Official MV)` part, with a `ft.` clause. [`normalize`] reduces both
//! the guess and the song's own title to what survives all of that, so the two are
//! compared on the same footing, and [`is_correct`] then compares them: one holds when a
//! cleaned title is contained in the guess, or when either the title or the artist is
//! close enough by Jaro-Winkler.
//!
//! Everything here is pure, so it is tested without Discord and without the sidecar.

use crate::utils::lyrics::{drop_brackets, feature_start};
use rand::{Rng, RngExt};
use strsim::jaro_winkler;

/// How close a guess has to be to count as the same name.
const THRESHOLD: f64 = 0.85;

/// A song shorter than this has nothing to choose a clip start in, so it plays from the
/// beginning.
const MIN_CLIP_SECS: f64 = 40.0;

/// Where a clip may start: between 20% and 60% of the song, so the chorus is not always
/// the part that plays.
const CLIP_FROM: f64 = 0.20;
const CLIP_SPAN: f64 = 0.40;

/// Reduce a guess, a title or an artist to what is compared.
///
/// Vietnamese accents go through [`deunicode`], everything is lower-cased, bracketed
/// parts and a `ft.` / `feat.` clause are dropped, only `[a-z0-9 ]` survives, and the
/// runs of spaces are squashed.
pub fn normalize(text: &str) -> String {
    let unaccented = deunicode::deunicode(text);
    let lowered = unaccented.to_lowercase();

    let collapsed = drop_brackets(&lowered)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let without_credit = match feature_start(&collapsed) {
        Some(offset) => &collapsed[..offset],
        None => collapsed.as_str(),
    };

    kept(without_credit)
}

/// Whether `guess` names this song: the cleaned title is in it, or it, or the artist, is
/// close enough to the title.
///
/// The artist is compared too, since plenty of players type `Sơn Tùng` for a song they
/// know by its singer. An empty guess is never right.
pub fn is_correct(guess: &str, title: &str, artist: Option<&str>) -> bool {
    let guess = normalize(guess);
    if guess.is_empty() {
        return false;
    }

    let title = normalize(title);
    if matches(&guess, &title) {
        return true;
    }

    artist.is_some_and(|artist| matches(&guess, &normalize(artist)))
}

/// The start position of a round's clip, in seconds: [`CLIP_FROM`] to
/// [`CLIP_FROM`] + [`CLIP_SPAN`] of the song, chosen at random. Zero when the duration is
/// unknown or too short to clip.
pub fn clip_start(duration_secs: f64, rng: &mut impl Rng) -> f64 {
    if !duration_secs.is_finite() || duration_secs < MIN_CLIP_SECS {
        return 0.0;
    }

    duration_secs * (CLIP_FROM + rng.random_range(0.0..=CLIP_SPAN))
}

/// `needle` and `haystack` count as the same name: one contains the other, or they are
/// close enough. Both are expected to be normalized, so an empty one never matches.
fn matches(guess: &str, candidate: &str) -> bool {
    if candidate.is_empty() {
        return false;
    }

    guess == candidate || guess.contains(candidate) || jaro_winkler(guess, candidate) >= THRESHOLD
}

/// Only `[a-z0-9 ]`, with the runs of spaces squashed to one.
fn kept(text: &str) -> String {
    let letters: String = text
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == ' ')
        .collect();

    letters.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accented_guess_matches_the_cleaned_title() {
        assert!(is_correct(
            "chung ta cua tuong lai",
            "Chúng Ta Của Tương Lai (Official MV)",
            None
        ));
    }

    #[test]
    fn a_guess_of_the_artist_matches() {
        assert!(is_correct(
            "son tung",
            "Chúng Ta Của Tương Lai",
            Some("Sơn Tùng M-TP")
        ));
    }

    #[test]
    fn an_unrelated_guess_does_not_match() {
        assert!(!is_correct("hello", "Bohemian Rhapsody", Some("Queen")));
    }

    #[test]
    fn one_typo_in_a_long_title_still_matches() {
        assert!(is_correct(
            "die with a smile on my face",
            "Die With A Smile (Official Music Video)",
            Some("Lady Gaga")
        ));
    }

    #[test]
    fn a_feature_clause_is_not_part_of_the_name() {
        assert!(is_correct(
            "die with a smile",
            "Die With A Smile ft. Bruno Mars",
            Some("Lady Gaga")
        ));
        assert_eq!(normalize("Song ft. X [Lyrics]"), "song");
        assert_eq!(
            normalize("Chúng Ta Của Tương Lai (Official MV)"),
            "chung ta cua tuong lai"
        );
    }

    #[test]
    fn clip_start_stays_between_twenty_and_sixty_percent() {
        let mut rng = rand::rng();
        let duration = 300.0;

        for _ in 0..200 {
            let start = clip_start(duration, &mut rng);
            assert!(
                (60.0..=180.0).contains(&start),
                "{start} is outside 20%-60% of {duration} s"
            );
        }
    }

    #[test]
    fn clip_start_is_zero_when_the_duration_is_unknown_or_short() {
        let mut rng = rand::rng();

        assert_eq!(clip_start(f64::NAN, &mut rng), 0.0);
        assert_eq!(clip_start(0.0, &mut rng), 0.0);
        assert_eq!(clip_start(39.0, &mut rng), 0.0);
    }
}
