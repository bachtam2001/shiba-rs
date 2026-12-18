//! What a round is worth, and how many votes it takes to move on.
//!
//! The speed of a correct guess sets the points; naming the artist in the same round is
//! worth one more. [`skip_votes_needed`] is how many players have to vote `>gskip` before
//! the answer goes up without anybody having guessed it.

use crate::game::matching::normalize;

/// Below this many seconds a guess is fast.
pub const FAST_SECS: f64 = 10.0;
/// Below this many seconds a guess counts as quick; anything later is the slow point.
pub const QUICK_SECS: f64 = 20.0;

/// What a correct guess is worth after `elapsed_secs`: 3 for a fast one, 2 for a quick
/// one, 1 for a slow one.
pub fn points(elapsed_secs: f64) -> u32 {
    if elapsed_secs < FAST_SECS {
        3
    } else if elapsed_secs < QUICK_SECS {
        2
    } else {
        1
    }
}

/// Whether the guess also named the artist of the song, which is worth one more point.
pub fn names_artist(guess: &str, artist: Option<&str>) -> bool {
    let artist = artist.map(normalize).unwrap_or_default();
    if artist.is_empty() {
        return false;
    }

    // Both sides are cleaned the same way [`crate::game::matching`] cleans them, so a
    // guess typed as `son tung mtp ft` still names the artist.
    normalize(guess).contains(&artist)
}

/// What the round gives: [`points`], plus one when a guess in it named the artist.
pub fn award(elapsed_secs: f64, artist_named: bool) -> u32 {
    points(elapsed_secs) + u32::from(artist_named)
}

/// How many players have to vote `>gskip` to end a round: half of them, never fewer than
/// one.
pub fn skip_votes_needed(players: usize) -> usize {
    players.div_ceil(2).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_of_a_guess_sets_the_points() {
        assert_eq!(points(0.0), 3);
        assert_eq!(points(9.9), 3);
        assert_eq!(points(10.0), 2);
        assert_eq!(points(19.9), 2);
        assert_eq!(points(20.0), 1);
        assert_eq!(points(25.0), 1);
    }

    #[test]
    fn naming_the_artist_is_worth_one_more_point() {
        assert_eq!(award(5.0, false), 3);
        assert_eq!(award(5.0, true), 4);
        assert_eq!(award(15.0, false), 2);
        assert_eq!(award(15.0, true), 3);
    }

    /// The bonus belongs to the round, not to the guesses: however many guesses in it name
    /// the artist, it is given once.
    #[test]
    fn the_artist_bonus_is_given_once_per_round() {
        let artist = Some("Sơn Tùng M-TP");
        let mut named = false;

        for guess in [
            "Sơn Tùng M-TP - Chúng Ta Của Tương Lai",
            "son tung mtp",
            "CHÚNG TA",
        ] {
            if names_artist(guess, artist) {
                named = true;
            }
        }

        assert!(named, "a guess that carries the artist names it");
        assert!(!names_artist("Chúng Ta Của Tương Lai", artist));
        assert_eq!(award(5.0, named), 4, "one bonus for the whole round");
        assert_eq!(award(5.0, false), 3, "a round nobody named the artist for");
    }

    #[test]
    fn half_the_players_skip_a_round_and_never_fewer_than_one() {
        assert_eq!(skip_votes_needed(1), 1);
        assert_eq!(skip_votes_needed(2), 1);
        assert_eq!(skip_votes_needed(3), 2);
        assert_eq!(skip_votes_needed(4), 2);
        assert_eq!(skip_votes_needed(20), 10);
        assert_eq!(skip_votes_needed(0), 1, "a vote is always asked for");
    }
}
