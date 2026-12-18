use crate::ytdl::YouTubeDl;
use serenity::all::UserId;
use songbird::tracks::TrackHandle;
use std::collections::HashSet;

#[derive(Debug)]
pub struct Playing {
    pub track_handle: TrackHandle,
    pub ytdlfile: YouTubeDl, // Metadata here is only for read purpose and not write behavior is supposed to happen
    /// Who has voted to skip this track. Fresh with the track, so the votes reset
    /// when the song changes.
    pub skip_votes: HashSet<UserId>,
    /// Where in the song this track was started (0 from the top). songbird counts the
    /// track's position from its own start, so a track restarted through ffmpeg at a
    /// point (a seek or an effect change with effects on) reads its song time as
    /// `source_start + position × rate`, see [`crate::player::filters::song_time`].
    pub source_start: f64,
}

#[derive(Debug, Clone, Copy)]
pub enum PlayState {
    Play,
    Pause,
    Skip,
    Stop,
}
