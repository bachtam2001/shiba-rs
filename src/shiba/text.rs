//! Text transforms for Shiba's text commands.
//!
//! Each one is a port of a loop from Shiba's `funny.py`. They are pure functions on
//! purpose, so the Vietnamese letter casing and the message limit can be tested
//! without a Discord connection.

use rand::RngExt;

/// Discord's limit on the body of a message, counted in characters.
pub const MESSAGE_LIMIT: usize = 2000;

/// The shout of someone who had nothing to shout at.
pub const EMPTY_SHOUT: &str = "ARGHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHH";

/// Cut a message to what Discord accepts, on a character boundary.
pub fn clip(text: &str) -> String {
    if text.chars().count() <= MESSAGE_LIMIT {
        return text.to_owned();
    }
    text.chars().take(MESSAGE_LIMIT).collect()
}

/// Change the case of every letter at random, the way `>mock` does. Anything that is
/// not a letter stays as it is.
pub fn mock(text: &str, rng: &mut impl RngExt) -> String {
    text.chars()
        .map(|character| {
            if !character.is_alphabetic() {
                return character.to_string();
            }
            if rng.random::<bool>() {
                character.to_uppercase().collect::<String>()
            } else {
                character.to_lowercase().collect::<String>()
            }
        })
        .collect()
}

/// Shout at something: upper-case its letters, repeat the last letter four more times
/// and add five exclamation marks. With nothing to shout at, it is only [`EMPTY_SHOUT`].
pub fn shout(text: &str) -> String {
    let mut shouted: String = text
        .chars()
        .map(|character| {
            if character.is_lowercase() {
                character.to_uppercase().collect::<String>()
            } else {
                character.to_string()
            }
        })
        .collect();

    if shouted.is_empty() {
        return EMPTY_SHOUT.to_owned();
    }

    let last = text.chars().last();
    if last.is_some_and(char::is_alphabetic) {
        let letter = last
            .expect("a non-empty text has a last character")
            .to_uppercase();
        for _ in 0..4 {
            shouted.extend(letter.clone());
        }
    }
    shouted.push_str("!!!!!");
    shouted
}

/// Turn a name into a hashtag: capitalize every word and join them without spaces.
pub fn hashtag(name: &str) -> String {
    name.split(' ').map(capitalize).collect()
}

/// Upper-case the first letter of a word and lower-case the rest, like the Python bot's
/// `str.capitalize()`.
fn capitalize(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut chars = lower.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Anything echoed back must fit in one message. Cutting by bytes would split a
    /// Vietnamese letter in half, so the cut is on characters.
    #[test]
    fn clip_keeps_two_thousand_characters_of_multibyte_text() {
        let clipped = clip(&"đ".repeat(2500));

        assert_eq!(clipped.chars().count(), MESSAGE_LIMIT);
        assert!(
            clipped.chars().all(|c| c == 'đ'),
            "a letter was cut in half"
        );
    }

    #[test]
    fn clip_leaves_short_text_whole() {
        assert_eq!(clip("Trong trường hợp này"), "Trong trường hợp này");
        assert_eq!(clip(""), "");
    }

    /// `>shout đi` upper-cases `đi` to `ĐI`, then repeats the last letter four more
    /// times and adds five `!`.
    #[test]
    fn shout_uppercases_and_stretches_the_last_letter() {
        assert_eq!(shout("đi"), "ĐIIIII!!!!!");
    }

    /// A last character that is not a letter is not repeated, only marked.
    #[test]
    fn shout_adds_only_marks_when_the_last_character_is_not_a_letter() {
        assert_eq!(shout("đi 1"), "ĐI 1!!!!!");
    }

    #[test]
    fn shout_without_text_is_the_long_argh() {
        assert_eq!(shout(""), EMPTY_SHOUT);
    }

    /// `>mock` only changes case, so the text has to survive it unchanged.
    #[test]
    fn mock_keeps_the_length_and_the_letters() {
        let input = "Đặng Minh Tâm, 2024!";
        let mocked = mock(input, &mut rand::rng());

        assert_eq!(mocked.chars().count(), input.chars().count());
        assert_eq!(mocked.to_lowercase(), input.to_lowercase());
    }

    #[test]
    fn hashtag_capitalizes_every_word_without_spaces() {
        assert_eq!(hashtag("minh tâm"), "MinhTâm");
        assert_eq!(hashtag(""), "");
    }
}
