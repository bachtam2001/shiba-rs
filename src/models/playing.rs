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
}

#[derive(Debug, Clone, Copy)]
pub enum PlayState {
    Play,
    Pause,
    Skip,
    Stop,
}
