use crate::models::{
    autoleave::AutoleaveType,
    guild::{repeat::RepeatMode, volume::GuildVolume},
};
use serde::{Deserialize, Serialize};
use serenity::model::prelude::UserId;
use std::collections::HashSet;

#[derive(Serialize, Deserialize, Debug)]
pub struct GuildConfig {
    pub auto_leave: AutoleaveType,
    /// What repeats: nothing, the song that is playing, or the whole queue.
    ///
    /// Defaulted, and read leniently: a `guilds.json` written before the modes existed
    /// carries a boolean, which is the song mode or none.
    #[serde(default)]
    pub repeat: RepeatMode,
    /// Keep playing after the queue runs out, from YouTube's mix of the last song.
    ///
    /// Defaulted, since a `guilds.json` written before the field existed must still load.
    #[serde(default)]
    pub autoplay: bool,
    pub volume: GuildVolume,
    pub banned: HashSet<UserId>,
}

impl Default for GuildConfig {
    fn default() -> Self {
        GuildConfig {
            auto_leave: AutoleaveType::On,
            repeat: RepeatMode::default(),
            autoplay: false,
            volume: GuildVolume::default(),
            banned: HashSet::default(),
        }
    }
}
