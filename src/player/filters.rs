//! Audio effects: the `ffmpeg` filter chain one server has on.
//!
//! An effect is a string of `ffmpeg` filters, and the chain is what every effect of the
//! server joins into, in the order they were turned on. Several can be on at once; they
//! last for the session and carry over to the next songs, because the chain is part of
//! the `Input` a track is played from.
//!
//! A chain is only built when something is on: with none, playback is the ordinary path,
//! with no `ffmpeg` anywhere. The values are checked here, so [`ffmpeg_chain`] never sees
//! one out of range.

/// One audio effect, with the value it was asked for.
///
/// [`Effect::name`] is the name the command answers to, and the key a second call
/// replaces: turning `bassboost 3` on while `bassboost 1` is on leaves one effect.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// Extra low end, `bass=g=` four times the level.
    BassBoost(u8),
    /// Faster and higher: `1.25` of the sample rate.
    Nightcore,
    /// Slower and lower: `0.8` of the sample rate.
    Vaporwave,
    /// Left and right alternating.
    EightD,
    /// The centre taken out of the stereo, so the vocals go with it.
    Karaoke,
    /// Faster or slower, `0.5` to `2.0`, at the same pitch.
    Speed(f32),
    /// Higher or lower, `0.5` to `2.0`, at the same speed.
    Pitch(f32),
    /// Volume pulsing.
    Tremolo,
    /// Pitch wobbling.
    Vibrato,
    /// One echo of the sound.
    Echo,
}

/// The lowest and highest speed and pitch the chain accepts. `atempo` only holds up
/// over this range, and past it the voice gets grainy.
pub const SPEED_RANGE: (f32, f32) = (0.5, 2.0);

/// The lowest and highest bass level.
pub const BASS_RANGE: (u8, u8) = (1, 5);

impl Effect {
    /// The name `/filter` takes for this effect.
    pub fn name(&self) -> &'static str {
        match self {
            Effect::BassBoost(_) => "bassboost",
            Effect::Nightcore => "nightcore",
            Effect::Vaporwave => "vaporwave",
            Effect::EightD => "8d",
            Effect::Karaoke => "karaoke",
            Effect::Speed(_) => "speed",
            Effect::Pitch(_) => "pitch",
            Effect::Tremolo => "tremolo",
            Effect::Vibrato => "vibrato",
            Effect::Echo => "echo",
        }
    }

    /// Does this effect change how fast time passes?
    ///
    /// Pitch is the one that looks like it should: `asetrate` moves the rate and
    /// `atempo` moves it straight back, so the song runs at the speed it did.
    fn rate(&self) -> f64 {
        match self {
            Effect::Nightcore => 1.25,
            Effect::Vaporwave => 0.8,
            Effect::Speed(speed) => f64::from(*speed),
            _ => 1.0,
        }
    }
}

/// The effects one server has on, in the order they were turned on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filters(Vec<Effect>);

impl Filters {
    /// Nothing is on: playback takes the ordinary path, with no `ffmpeg`.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The effects in the order they were turned on.
    pub fn iter(&self) -> std::slice::Iter<'_, Effect> {
        self.0.iter()
    }

    /// Turn `effect` on, replacing the one of the same kind if there already is one.
    pub fn turn_on(&mut self, effect: Effect) {
        let name = effect.name();
        self.0.retain(|on| on.name() != name);
        self.0.push(effect);
    }

    /// Turn everything off.
    pub fn turn_off(&mut self) {
        self.0.clear();
    }
}

/// The `ffmpeg` filter chain for these effects, or [`None`] when there are none.
///
/// The effects are joined in the order they were turned on, so the chain plays them one
/// after another. Every value in it is inside its range: [`effect`] rejects the rest
/// before a chain is ever built.
pub fn ffmpeg_chain(filters: &Filters) -> Option<String> {
    if filters.is_empty() {
        return None;
    }

    let chain = filters
        .iter()
        .map(component)
        .collect::<Vec<String>>()
        .join(",");

    Some(chain)
}

/// Where in the source the position `output_secs` of the played audio comes from.
///
/// An effect that speeds the song up plays more of the source in the same second, so the
/// point a listener has reached is further into the file. Restarting a track at this
/// position keeps it where it was, whatever the chain.
/// The point of the song a listener has reached: the point the track was started at,
/// plus the played time converted through the effects that are on. Every time a user
/// sees or types (`/seek`, `/forward`, an effect change) is song time.
pub fn song_time(source_start: f64, position_secs: f64, filters: &Filters) -> f64 {
    source_start + source_position(position_secs, filters)
}

pub fn source_position(output_secs: f64, filters: &Filters) -> f64 {
    let rate = filters
        .iter()
        .fold(1.0, |rate, effect| rate * effect.rate());

    output_secs * rate
}

/// What the user asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Turn everything off.
    Off,
    /// Turn this effect on.
    On(Effect),
}

/// What is wrong with what was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterError {
    /// Not an effect, and not `off`.
    Unknown,
    /// A value that is missing, not a number, or out of range.
    BadValue,
}

/// Read a request: the name the command was invoked with and the rest of the message.
///
/// An alias already names the effect -- `>nightcore`, `>speed 1.5` -- so what follows an
/// alias invocation is only its value, while `>filter speed 1.5` names the effect first.
pub fn request(invoked: &str, spec: Option<&str>) -> Result<Request, FilterError> {
    let mut words = spec.unwrap_or_default().split_whitespace();

    let invoked = invoked.to_ascii_lowercase();
    let name = if ALIASES.contains(&invoked.as_str()) {
        invoked
    } else {
        words.next().unwrap_or_default().to_ascii_lowercase()
    };

    if name == "off" {
        return Ok(Request::Off);
    }

    let value = match words.next() {
        None => None,
        Some(word) => Some(word.parse::<f32>().map_err(|_| FilterError::BadValue)?),
    };

    effect(&name, value).map(Request::On)
}

/// The names that are the `filter` command's own: they name the effect already.
const ALIASES: [&str; 5] = ["bassboost", "nightcore", "8d", "speed", "pitch"];

/// One effect from its name and its value.
///
/// A name nobody knows is [`FilterError::Unknown`], and a value that is missing, not a
/// number or out of range is [`FilterError::BadValue`]. `bassboost` with no level takes
/// the lowest one; the two that scale the song need one to scale it by.
pub fn effect(name: &str, value: Option<f32>) -> Result<Effect, FilterError> {
    let name = name.to_ascii_lowercase();

    let level = |value: Option<f32>| -> Result<u8, FilterError> {
        match value {
            // No level asked for: the lightest one.
            None => Ok(BASS_RANGE.0),
            Some(value) => {
                let level = value.round();
                if level >= BASS_RANGE.0 as f32 && level <= BASS_RANGE.1 as f32 {
                    Ok(level as u8)
                } else {
                    Err(FilterError::BadValue)
                }
            }
        }
    };

    let plain = |value: Option<f32>| -> Result<(), FilterError> {
        // An effect that takes no value has nothing for one to mean.
        match value {
            None => Ok(()),
            Some(_) => Err(FilterError::BadValue),
        }
    };

    let scale = |value: Option<f32>| -> Result<f32, FilterError> {
        let (low, high) = SPEED_RANGE;
        match value {
            Some(value) if value >= low && value <= high => Ok(value),
            _ => Err(FilterError::BadValue),
        }
    };

    match name.as_str() {
        "bassboost" => Ok(Effect::BassBoost(level(value)?)),
        "nightcore" => {
            plain(value)?;
            Ok(Effect::Nightcore)
        }
        "vaporwave" => {
            plain(value)?;
            Ok(Effect::Vaporwave)
        }
        "8d" => {
            plain(value)?;
            Ok(Effect::EightD)
        }
        "karaoke" => {
            plain(value)?;
            Ok(Effect::Karaoke)
        }
        "speed" => Ok(Effect::Speed(scale(value)?)),
        "pitch" => Ok(Effect::Pitch(scale(value)?)),
        "tremolo" => {
            plain(value)?;
            Ok(Effect::Tremolo)
        }
        "vibrato" => {
            plain(value)?;
            Ok(Effect::Vibrato)
        }
        "echo" => {
            plain(value)?;
            Ok(Effect::Echo)
        }
        _ => Err(FilterError::Unknown),
    }
}

/// One effect's filters.
fn component(effect: &Effect) -> String {
    match effect {
        Effect::BassBoost(level) => format!("bass=g={}", 4 * u16::from(*level)),
        Effect::Nightcore => "asetrate=48000*1.25,aresample=48000".to_owned(),
        Effect::Vaporwave => "asetrate=48000*0.8,aresample=48000".to_owned(),
        Effect::EightD => "apulsator=hz=0.125".to_owned(),
        Effect::Karaoke => "pan=stereo|c0=0.5*c0-0.5*c1|c1=0.5*c1-0.5*c0".to_owned(),
        Effect::Speed(speed) => format!("atempo={}", number(*speed)),
        Effect::Pitch(pitch) => format!(
            "asetrate=48000*{},aresample=48000,atempo={}",
            number(*pitch),
            number(1.0 / *pitch),
        ),
        Effect::Tremolo => "tremolo=f=5:d=0.5".to_owned(),
        Effect::Vibrato => "vibrato=f=5:d=0.5".to_owned(),
        Effect::Echo => "aecho=0.8:0.88:60:0.4".to_owned(),
    }
}

/// A value as `ffmpeg` reads it: `1.5`, not `1.5000001`, and `1`, not `1.0`.
fn number(value: f32) -> String {
    format!("{}", value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(effect: Effect) -> Filters {
        let mut filters = Filters::default();
        filters.turn_on(effect);
        filters
    }

    /// With nothing on there is no chain, so playback is the ordinary path.
    #[test]
    fn no_effects_make_no_chain() {
        assert!(ffmpeg_chain(&Filters::default()).is_none());
    }

    /// Bass boost is `bass=g=` four times the level.
    #[test]
    fn bass_boost_scales_with_its_level() {
        assert_eq!(
            ffmpeg_chain(&on(Effect::BassBoost(1))).as_deref(),
            Some("bass=g=4")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::BassBoost(3))).as_deref(),
            Some("bass=g=12")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::BassBoost(5))).as_deref(),
            Some("bass=g=20")
        );
    }

    /// Nightcore plays faster and higher, vaporwave slower and lower.
    #[test]
    fn nightcore_and_vaporwave_resample() {
        assert_eq!(
            ffmpeg_chain(&on(Effect::Nightcore)).as_deref(),
            Some("asetrate=48000*1.25,aresample=48000")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Vaporwave)).as_deref(),
            Some("asetrate=48000*0.8,aresample=48000")
        );
    }

    /// The effects that are single filter strings.
    #[test]
    fn the_fixed_effects_are_their_filters() {
        assert_eq!(
            ffmpeg_chain(&on(Effect::EightD)).as_deref(),
            Some("apulsator=hz=0.125")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Karaoke)).as_deref(),
            Some("pan=stereo|c0=0.5*c0-0.5*c1|c1=0.5*c1-0.5*c0")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Tremolo)).as_deref(),
            Some("tremolo=f=5:d=0.5")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Vibrato)).as_deref(),
            Some("vibrato=f=5:d=0.5")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Echo)).as_deref(),
            Some("aecho=0.8:0.88:60:0.4")
        );
    }

    /// Speed and pitch: speed moves the tempo, pitch moves the rate and puts the tempo
    /// back where it was.
    #[test]
    fn speed_and_pitch_scale_the_song() {
        assert_eq!(
            ffmpeg_chain(&on(Effect::Speed(1.5))).as_deref(),
            Some("atempo=1.5")
        );
        assert_eq!(
            ffmpeg_chain(&on(Effect::Pitch(1.5))).as_deref(),
            Some("asetrate=48000*1.5,aresample=48000,atempo=0.6666667")
        );
    }

    /// Several effects are joined in the order they were turned on.
    #[test]
    fn several_effects_join_in_order() {
        let mut filters = Filters::default();
        filters.turn_on(Effect::BassBoost(2));
        filters.turn_on(Effect::Nightcore);

        assert_eq!(
            ffmpeg_chain(&filters).as_deref(),
            Some("bass=g=8,asetrate=48000*1.25,aresample=48000")
        );
    }

    /// Turning one on again replaces the one of the same kind and keeps its place out
    /// of the others.
    #[test]
    fn turning_one_on_twice_replaces_it() {
        let mut filters = Filters::default();
        filters.turn_on(Effect::BassBoost(1));
        filters.turn_on(Effect::Echo);
        filters.turn_on(Effect::BassBoost(4));

        assert_eq!(
            filters.iter().copied().collect::<Vec<_>>(),
            vec![Effect::Echo, Effect::BassBoost(4)]
        );
        assert_eq!(
            ffmpeg_chain(&filters).as_deref(),
            Some("aecho=0.8:0.88:60:0.4,bass=g=16")
        );
    }

    /// Everything off leaves nothing on.
    #[test]
    fn turning_off_clears_everything() {
        let mut filters = on(Effect::Nightcore);
        filters.turn_on(Effect::Echo);
        filters.turn_off();

        assert!(filters.is_empty());
        assert!(ffmpeg_chain(&filters).is_none());
    }

    /// A song played faster has been through more of the file, so the point a listener
    /// reached is further in.
    #[test]
    fn a_faster_song_is_further_into_the_source() {
        assert_eq!(source_position(60.0, &Filters::default()), 60.0);
        assert_eq!(source_position(60.0, &on(Effect::BassBoost(3))), 60.0);
        assert_eq!(source_position(60.0, &on(Effect::Nightcore)), 75.0);
        assert_eq!(source_position(60.0, &on(Effect::Vaporwave)), 48.0);
        assert_eq!(source_position(60.0, &on(Effect::Speed(2.0))), 120.0);
    }

    /// Pitch changes the note and not the speed, so the point is the one it was.
    #[test]
    fn pitch_leaves_the_position_alone() {
        assert_eq!(source_position(60.0, &on(Effect::Pitch(1.5))), 60.0);

        let mut filters = on(Effect::Speed(2.0));
        filters.turn_on(Effect::Pitch(1.5));
        assert_eq!(source_position(60.0, &filters), 120.0);
    }

    /// Every name is read, and the values that scale something are checked.
    #[test]
    fn every_effect_is_read() {
        assert_eq!(effect("bassboost", Some(3.0)), Ok(Effect::BassBoost(3)));
        assert_eq!(effect("bassboost", None), Ok(Effect::BassBoost(1)));
        assert_eq!(effect("nightcore", None), Ok(Effect::Nightcore));
        assert_eq!(effect("VAPORWAVE", None), Ok(Effect::Vaporwave));
        assert_eq!(effect("8D", None), Ok(Effect::EightD));
        assert_eq!(effect("karaoke", None), Ok(Effect::Karaoke));
        assert_eq!(effect("speed", Some(1.5)), Ok(Effect::Speed(1.5)));
        assert_eq!(effect("pitch", Some(0.5)), Ok(Effect::Pitch(0.5)));
        assert_eq!(effect("tremolo", None), Ok(Effect::Tremolo));
        assert_eq!(effect("vibrato", None), Ok(Effect::Vibrato));
        assert_eq!(effect("echo", None), Ok(Effect::Echo));
    }

    /// Out of range and unparsable values are rejected before a chain is built.
    #[test]
    fn out_of_range_values_are_rejected() {
        assert_eq!(effect("bassboost", Some(0.0)), Err(FilterError::BadValue));
        assert_eq!(effect("bassboost", Some(6.0)), Err(FilterError::BadValue));
        assert_eq!(effect("speed", Some(0.4)), Err(FilterError::BadValue));
        assert_eq!(effect("speed", Some(2.1)), Err(FilterError::BadValue));
        assert_eq!(effect("speed", None), Err(FilterError::BadValue));
        assert_eq!(effect("pitch", Some(3.0)), Err(FilterError::BadValue));
        assert_eq!(effect("nightcore", Some(1.0)), Err(FilterError::BadValue));
        assert_eq!(effect("nope", None), Err(FilterError::Unknown));
    }

    /// `>filter` takes the effect first and its value after it.
    #[test]
    fn the_command_takes_the_effect_first() {
        assert_eq!(
            request("filter", Some("speed 1.5")),
            Ok(Request::On(Effect::Speed(1.5)))
        );
        assert_eq!(
            request("filter", Some("nightcore")),
            Ok(Request::On(Effect::Nightcore))
        );
        assert_eq!(request("filter", Some("off")), Ok(Request::Off));
        assert_eq!(
            request("filter", Some("bassboost")),
            Ok(Request::On(Effect::BassBoost(1)))
        );
    }

    /// An alias is the effect, so what follows it is only the value.
    #[test]
    fn an_alias_already_names_the_effect() {
        assert_eq!(
            request("speed", Some("1.5")),
            Ok(Request::On(Effect::Speed(1.5)))
        );
        assert_eq!(
            request("bassboost", Some("4")),
            Ok(Request::On(Effect::BassBoost(4)))
        );
        assert_eq!(
            request("nightcore", None),
            Ok(Request::On(Effect::Nightcore))
        );
        assert_eq!(request("8d", None), Ok(Request::On(Effect::EightD)));
    }

    /// Nothing typed, and something unknown, are not a request.
    #[test]
    fn an_unknown_request_is_rejected() {
        assert_eq!(request("filter", None), Err(FilterError::Unknown));
        assert_eq!(
            request("filter", Some("nonsense")),
            Err(FilterError::Unknown)
        );
        assert_eq!(request("speed", Some("fast")), Err(FilterError::BadValue));
    }
}
