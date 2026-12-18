//! What repeats, and the way a server's stored setting is read.

use poise::ChoiceParameter;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, Visitor},
};

/// What a server repeats when a song ends.
///
/// `Queue` is the whole queue turning over: every finished song goes back to the end, so
/// the queue never runs out while it is on.
#[derive(
    ChoiceParameter, Serialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash, strum::Display,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RepeatMode {
    /// Nothing repeats: the next queued song plays.
    #[default]
    #[name = "off"]
    Off,
    /// The song that is playing plays again.
    #[name = "song"]
    Song,
    /// Every finished song goes back to the end of the queue.
    #[name = "queue"]
    Queue,
}

/// A stored setting is read leniently, since a file written before the modes existed
/// spells it as a boolean: `true` was repeating, which is `Song`, and `false` is `Off`.
///
/// The names are accepted case-insensitively so a hand-edited `config` file or an older
/// `guilds.json` row both load.
impl<'de> Deserialize<'de> for RepeatMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        // `deserialize_any`, not `deserialize_enum`: the value may be a boolean.
        deserializer.deserialize_any(RepeatModeValue)
    }
}

struct RepeatModeValue;

impl<'de> Visitor<'de> for RepeatModeValue {
    type Value = RepeatMode;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("`true`, `false`, `off`, `song` or `queue`")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E>
    where
        E: Error,
    {
        Ok(if value {
            RepeatMode::Song
        } else {
            RepeatMode::Off
        })
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: Error,
    {
        match value.to_ascii_lowercase().as_str() {
            "off" | "false" => Ok(RepeatMode::Off),
            "song" | "on" | "true" => Ok(RepeatMode::Song),
            "queue" => Ok(RepeatMode::Queue),
            other => Err(E::invalid_value(serde::de::Unexpected::Str(other), &self)),
        }
    }
}

/// What `/repeat` ends up as, from its argument.
///
/// With no argument the server's own setting is flipped between [`RepeatMode::Off`] and
/// [`RepeatMode::Song`], the way `>loop` toggled it, since the command has nothing else to
/// ask for: it cannot guess between a song and the whole queue on its own.
pub fn resolve(current: RepeatMode, choice: Option<RepeatMode>) -> RepeatMode {
    match choice {
        Some(mode) => mode,
        None => match current {
            RepeatMode::Off => RepeatMode::Song,
            RepeatMode::Song | RepeatMode::Queue => RepeatMode::Off,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn de(json: &str) -> RepeatMode {
        serde_json::from_str(json).expect("a stored repeat setting must load")
    }

    /// The setting a server carries today is a boolean, and a queue file that fails to
    /// load costs it its whole queue.
    #[test]
    fn a_stored_bool_still_loads_as_song_or_off() {
        assert_eq!(de("true"), RepeatMode::Song);
        assert_eq!(de("false"), RepeatMode::Off);
    }

    /// The modes themselves load, whatever the case they are written in.
    #[test]
    fn the_stored_modes_load() {
        assert_eq!(de("\"off\""), RepeatMode::Off);
        assert_eq!(de("\"song\""), RepeatMode::Song);
        assert_eq!(de("\"queue\""), RepeatMode::Queue);
        assert_eq!(de("\"QUEUE\""), RepeatMode::Queue);
    }

    /// A saved setting reads back as what it was, and stays readable.
    #[test]
    fn a_saved_mode_loads_back_as_itself() {
        for mode in [RepeatMode::Off, RepeatMode::Song, RepeatMode::Queue] {
            let saved = serde_json::to_string(&mode).expect("a mode must serialise");
            assert_eq!(de(&saved), mode, "`{mode}` must survive a save and load");
        }
    }

    /// A name that is neither a mode nor a boolean is the user's or the file's mistake,
    /// not something to guess at.
    #[test]
    fn a_stored_value_that_is_neither_loads_as_an_error() {
        assert!(serde_json::from_str::<RepeatMode>("\"maybe\"").is_err());
    }

    /// An argument sets the mode as asked.
    #[test]
    fn an_argument_sets_the_mode() {
        assert_eq!(
            resolve(RepeatMode::Off, Some(RepeatMode::Queue)),
            RepeatMode::Queue
        );
        assert_eq!(
            resolve(RepeatMode::Queue, Some(RepeatMode::Song)),
            RepeatMode::Song
        );
        assert_eq!(
            resolve(RepeatMode::Song, Some(RepeatMode::Off)),
            RepeatMode::Off
        );
    }

    /// `>loop` with no argument flipped repeating over, both ways, and it cannot reach
    /// queue repeating on its own.
    #[test]
    fn no_argument_toggles_between_song_and_off() {
        assert_eq!(resolve(RepeatMode::Off, None), RepeatMode::Song);
        assert_eq!(resolve(RepeatMode::Song, None), RepeatMode::Off);
        assert_eq!(resolve(RepeatMode::Queue, None), RepeatMode::Off);
    }
}
