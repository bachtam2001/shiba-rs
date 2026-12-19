//! Moving the song that is playing, whichever way it is being played.
//!
//! Songbird seeks a stream symphonia decodes. The raw PCM an `ffmpeg` filter chain hands
//! over has no position to seek to, so a server with effects on gets its track started
//! again at the point asked for instead. Both are what `/seek`, `/forward`, `/backward`,
//! `/replay` and the guess game's clip mean by "N seconds in".

use crate::{
    models::{alias::Context, error::CommandError},
    player::{
        self, PlayContext,
        filters::{Filters, ffmpeg_chain},
    },
    ytdl::YouTubeDl,
};
use songbird::tracks::TrackHandle;
use std::time::Duration;
use tracing::instrument;

/// How a move reaches its target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// Seek the stream in place.
    Seek(f64),
    /// Start the track again at `start` seconds into its own source.
    Restart(f64),
}

/// Decide how `target` seconds into the played song is reached, given the effects the
/// server has on: with none the stream is seeked, with any the track is started again.
pub fn move_of(target: f64, filters: &Filters) -> Move {
    match ffmpeg_chain(filters) {
        None => Move::Seek(target),
        // `target` is song time, which is where ffmpeg's input-side `-ss` starts.
        Some(_) => Move::Restart(target),
    }
}

/// Move the playing song to `target` seconds into it, however this server plays it.
///
/// `ytdlfile` and `track_handle` are the ones the caller took out of `playing` before it
/// awaited anything, so the move works on the track that was found and not on one that
/// may have replaced it meanwhile.
#[instrument(name = "seek_to", skip_all, fields(target))]
pub async fn seek_to(
    ctx: Context<'_>,
    ytdlfile: &YouTubeDl,
    track_handle: &TrackHandle,
    target: f64,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone out and release the guard before awaiting: the queue is one map every guild
    // shares, and an extract held under it blocks the write another guild's command makes.
    let filters = ctx
        .data()
        .guilds
        .entry(guild_id)
        .or_default()
        .filters
        .clone();

    match move_of(target, &filters) {
        Move::Seek(seconds) => {
            track_handle
                .seek_async(Duration::from_secs_f64(seconds))
                .await?;
            tracing::info!(target = seconds, "seek success");
            Ok(())
        }
        Move::Restart(start) => {
            let Some(call) = songbird::get(ctx.serenity_context())
                .await
                .unwrap()
                .get(guild_id)
            else {
                // Nothing to restart a track on: the bot is not in a voice channel.
                return Err(CommandError::InvalidOperation {
                    cause: "voice channel",
                });
            };

            tracing::info!(start, "restarting the track at a point in it");
            player::play_from(
                PlayContext::try_from(ctx)?,
                call,
                ytdlfile.clone(),
                Some(start),
            )
            .await?;

            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Move, move_of};
    use crate::player::filters::{Effect, Filters};

    fn on(effect: Effect) -> Filters {
        let mut filters = Filters::default();
        filters.turn_on(effect);
        filters
    }

    /// With nothing on, the song is moved by seeking the stream in place.
    #[test]
    fn with_no_effects_the_stream_is_seeked() {
        assert_eq!(move_of(30.0, &Filters::default()), Move::Seek(30.0));
    }

    /// With effects on, the stream cannot be seeked, so the track is started again. The
    /// target is song time (`/seek 30` means 0:30 of the song), whatever the speed.
    #[test]
    fn with_effects_on_the_track_is_started_again() {
        assert_eq!(
            move_of(30.0, &on(Effect::BassBoost(3))),
            Move::Restart(30.0)
        );
        assert_eq!(move_of(30.0, &on(Effect::Nightcore)), Move::Restart(30.0));
    }

    /// The song time of a track restarted at 60 s and played for 20 s at nightcore speed
    /// (1.25x) is 60 + 25; with no effects its own clock is the song time.
    #[test]
    fn song_time_adds_the_start_and_the_played_time_at_its_speed() {
        use crate::player::filters::song_time;
        assert_eq!(song_time(60.0, 20.0, &on(Effect::Nightcore)), 85.0);
        assert_eq!(song_time(0.0, 42.0, &Filters::default()), 42.0);
    }
}
