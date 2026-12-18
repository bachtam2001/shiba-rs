use crate::{
    message::TurtoMessageKind::{LiveSeek, NotPlaying, SeekSuccess},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::{seek::seek_to, turto_say},
    ytdl::live,
};
use songbird::tracks::PlayMode;
use tracing::{Span, instrument};

/// How far a relative seek moves when nothing was asked for. `/backward` uses it too.
pub(crate) const DEFAULT_SECONDS: u64 = 10;

/// Where a relative seek lands: `position` moved by `offset`, kept inside the song.
///
/// A song of unknown length has no end to be held to, so the position is whatever the
/// offset lands on; a known length clamps both ends, so a seek never runs past the song
/// nor before its start.
pub fn seek_target(position: u64, offset: i64, length: Option<u64>) -> u64 {
    let moved = (position as i64 + offset).max(0);

    match length {
        Some(length) => moved.min(length as i64) as u64,
        None => moved as u64,
    }
}

/// Move the playing song `seconds` from where it is, forward or back.
///
/// `/forward` and `/backward` are the same seek with a sign, so they share this: a live
/// stream has no position to move, and is answered the way `/seek` answers one.
pub(crate) async fn seek_relative(
    ctx: Context<'_>,
    seconds: u64,
    forward: bool,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone out and release the guard before awaiting: `playing` is one map shared by
    // every guild, and a seek round-trip held under its read lock blocks the write
    // `player::spawn_playback` needs to start a track anywhere.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| {
            (
                playing.ytdlfile.clone(),
                playing.track_handle.clone(),
                playing.source_start,
            )
        });
    let Some((ytdlfile, track_handle, source_start)) = current else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    let meta = ytdlfile.fetch_metadata().await?;
    if live::is_live(&meta) {
        turto_say(ctx, LiveSeek).await?;
        return Ok(());
    }

    let Ok(info) = track_handle.get_info().await else {
        // A track that has ended has no position to move from.
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };
    if info.playing == PlayMode::Stop || info.playing == PlayMode::End {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    }

    let offset = if forward {
        seconds as i64
    } else {
        -(seconds as i64)
    };
    // Song time, not the track's own clock: a track restarted at a point, or played
    // faster or slower, has a position that is not where the song is.
    let filters = ctx
        .data()
        .guilds
        .entry(guild_id)
        .or_default()
        .filters
        .clone();
    let now =
        crate::player::filters::song_time(source_start, info.position.as_secs_f64(), &filters);
    let target = seek_target(now as u64, offset, meta.duration.map(|t| t as u64));

    seek_to(ctx, &ytdlfile, &track_handle, target as f64).await?;

    tracing::info!(target, forward, "relative seek success");

    turto_say(ctx, SeekSuccess).await?;
    Ok(())
}

#[turto_command(
    short = "Skip ahead in the song that is playing.",
    long = "Move `seconds` forward in the song that is playing, `seconds` ten by default. The position is kept inside the song, so it never runs past its end."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("fw"))]
#[instrument(
    name = "forward",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(seconds)
)]
pub async fn forward(
    ctx: Context<'_>,
    #[description = "How many seconds to move forward, ten by default"]
    #[min = 0]
    seconds: Option<u64>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    seek_relative(ctx, seconds.unwrap_or(DEFAULT_SECONDS), true).await
}

#[cfg(test)]
mod tests {
    use super::seek_target;

    /// A seek forward lands where it points to.
    #[test]
    fn moving_forward_from_a_position_moves_ahead() {
        assert_eq!(seek_target(30, 10, Some(120)), 40);
    }

    /// A seek never runs past the end of the song.
    #[test]
    fn moving_forward_past_the_end_stays_at_the_end() {
        assert_eq!(seek_target(115, 10, Some(120)), 120);
    }

    /// A seek back never goes before the start.
    #[test]
    fn moving_backward_before_the_start_stays_at_the_start() {
        assert_eq!(seek_target(5, -10, Some(120)), 0);
        assert_eq!(seek_target(0, -1, Some(120)), 0);
    }

    /// A song whose length was never resolved has no end to be held to, so the position
    /// simply moves.
    #[test]
    fn an_unknown_length_only_moves_the_position() {
        assert_eq!(seek_target(30, 10, None), 40);
        assert_eq!(seek_target(5, -10, None), 0);
    }
}
