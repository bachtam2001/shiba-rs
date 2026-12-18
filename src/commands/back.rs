use crate::{
    message::TurtoMessageKind::{
        BotNotInVoiceChannel, DifferentVoiceChannel, NoHistory, NotPlaying,
    },
    models::{alias::Context, error::CommandError, playing::PlayState},
    player::{self, PlayContext},
    turto_command,
    utils::{
        create_playing_embed,
        guild::{GuildUtil, VoiceChannelState},
        turto_say,
    },
};
use poise::CreateReply;
use tracing::{Span, instrument};

#[turto_command(
    short = "Play the song that played before this one.",
    long = "Play the song that played before the current one, out of the last 50 songs this server played. The current song goes to the front of the queue, so it plays again when the queue comes back to it."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "back",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn back(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let bot_id = ctx.cache().current_user().id;
    let user_id = ctx.author().id;
    let vc_stat = ctx
        .guild()
        .ok_or(CommandError::GuildOnly)?
        .cmp_voice_channel(&bot_id, &user_id);

    match vc_stat {
        VoiceChannelState::Different(bot, _) | VoiceChannelState::OnlyFirst(bot) => {
            turto_say(ctx, DifferentVoiceChannel { bot }).await?;
            return Ok(());
        }
        VoiceChannelState::OnlySecond(_) | VoiceChannelState::None => {
            turto_say(ctx, BotNotInVoiceChannel).await?;
            return Ok(());
        }
        VoiceChannelState::Same(_) => (),
    }

    let Some(call) = songbird::get(ctx.serenity_context())
        .await
        .unwrap()
        .get(guild_id)
    else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // Clone out and release the guard before awaiting: `playing` is one map shared by
    // every guild, and a read lock held across a Discord round-trip blocks the write
    // `player::spawn_playback` needs to start a track anywhere.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.ytdlfile.clone());
    let Some(current) = current else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // One guard does both halves: the previous song leaves the history and the current
    // one takes the first place in the queue. With nothing in the history the queue is
    // left as it was.
    let previous = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        let previous = guild_data.history.pop_back();
        if previous.is_some() {
            guild_data.playlist.push_front(current.clone());
        }

        previous
    };

    let Some(previous) = previous else {
        tracing::info!("nothing played yet to go back to");
        turto_say(ctx, NoHistory).await?;
        return Ok(());
    };

    crate::db::persist(ctx.data(), guild_id).await;

    // Starting a track can take seconds, so the reply is deferred first.
    ctx.defer().await?;

    tracing::info!(url = previous.url(), "playing the previous song");

    let metadata = player::play_track(PlayContext::try_from(ctx)?, call, previous).await?;

    tracing::info!("back success");

    ctx.send(CreateReply::default().embed(create_playing_embed(
        ctx,
        Some(PlayState::Play),
        &metadata,
    )))
    .await?;

    Ok(())
}
