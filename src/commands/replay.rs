use crate::{
    message::TurtoMessageKind::{NotPlaying, SeekSuccess},
    models::{alias::Context, error::CommandError},
    player::{self, PlayContext},
    turto_command,
    utils::{create_playing_embed, seek::seek_to, turto_say},
    ytdl::live,
};
use poise::CreateReply;
use tracing::{Span, instrument};

#[turto_command(
    short = "Start the song over from the beginning.",
    long = "Start the song that is playing over from the beginning. A live stream has no position, so it is started again from the top of the stream."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "replay",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn replay(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone out and release the guard before awaiting: `playing` is one map shared by
    // every guild, and a read lock held across an extract blocks the write
    // `player::spawn_playback` needs to start a track anywhere.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| (playing.ytdlfile.clone(), playing.track_handle.clone()));
    let Some((ytdlfile, track_handle)) = current else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    let metadata = ytdlfile.fetch_metadata().await?;

    // A live stream has no position to restart from, so it is started again: a fresh
    // stream from the top of the broadcast.
    if live::is_live(&metadata) {
        let Some(call) = songbird::get(ctx.serenity_context())
            .await
            .unwrap()
            .get(guild_id)
        else {
            turto_say(ctx, NotPlaying).await?;
            return Ok(());
        };

        ctx.defer().await?;
        let url = ytdlfile.url().to_owned();
        tracing::info!(url, "replaying the live stream");

        player::play_track(PlayContext::try_from(ctx)?, call, ytdlfile).await?;

        tracing::info!("replay success");

        ctx.send(CreateReply::default().embed(create_playing_embed(ctx, None, &metadata)))
            .await?;
        return Ok(());
    }

    ctx.defer().await?;
    // A replay is a move to the top of the song: sought in place, or started again
    // through the effects this server has on.
    seek_to(ctx, &ytdlfile, &track_handle, 0.0).await?;

    tracing::info!("replay success");

    turto_say(ctx, SeekSuccess).await?;

    Ok(())
}
