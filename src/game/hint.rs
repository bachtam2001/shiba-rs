//! The hint of a round: the title with most of its letters hidden.
//!
//! Every word keeps its first letter, everything that is not a letter stays as it is, and
//! the rest becomes `_`, so `Chúng Ta Của Tương Lai` reads as `C____ T_ C__ T____ L__`.

/// How long a round runs before its hint is posted.
pub const HINT_SECS: u64 = 15;

/// `title` with most of its letters hidden.
pub fn hint(title: &str) -> String {
    let mut hinted = String::with_capacity(title.len());
    let mut in_word = false;

    for letter in title.chars() {
        if letter.is_alphabetic() {
            // A letter opens a word only after something that is not a letter, so the
            // first one is kept and every later one is hidden.
            hinted.push(if in_word { '_' } else { letter });
            in_word = true;
        } else {
            hinted.push(letter);
            in_word = false;
        }
    }

    hinted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_keeps_its_first_letter() {
        assert_eq!(hint("Chúng Ta Của Tương Lai"), "C____ T_ C__ T____ L__");
        assert_eq!(hint("See You Again"), "S__ Y__ A____");
        assert_eq!(hint("Ai Cho Tôi Đi Bộ Nhé!"), "A_ C__ T__ Đ_ B_ N__!");
    }

    #[test]
    fn nothing_is_lost_and_nothing_is_invented() {
        assert_eq!(hint(""), "");
        assert_eq!(hint("404"), "404");
        assert_eq!(
            hint("  a  b "),
            "  a  b ",
            "a letter that opens its word is kept, whatever its case"
        );
        assert_eq!(
            hint(" Queen: Bohemian Rhapsody "),
            " Q____: B_______ R_______ "
        );
    }
}
