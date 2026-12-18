use crate::{
    message::TurtoMessageKind::{
        AlreadyVoted, BotNotInVoiceChannel, DifferentVoiceChannel, NotPlaying, Skip, SkipVote,
    },
    models::{alias::Context, error::CommandError, playing::PlayState},
    player::{self, PlayContext, vote},
    turto_command,
    utils::{
        create_playing_embed,
        guild::{GuildUtil, VoiceChannelState},
        turto_say,
    },
};
use poise::CreateReply;
use serenity::all::{ChannelId, UserId};
use std::collections::HashSet;
use tracing::{Span, instrument};

#[turto_command(
    short = "Vote to skip the currently playing item.",
    long = "Vote to skip the currently playing item. The requester skips it at once, anyone else votes: a skip needs a majority of the non-bot listeners in the channel, three votes at most. The votes reset when the song changes."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("s"))]
#[instrument(
    name = "skip",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn skip(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let bot_id = ctx.cache().current_user().id;
    let user_id = ctx.author().id;
    let vc_stat = ctx
        .guild()
        .ok_or(CommandError::GuildOnly)?
        .cmp_voice_channel(&bot_id, &user_id);

    let bot_channel = match vc_stat {
        VoiceChannelState::Different(bot, _) | VoiceChannelState::OnlyFirst(bot) => {
            turto_say(ctx, DifferentVoiceChannel { bot }).await?;
            return Ok(());
        }
        VoiceChannelState::OnlySecond(_) | VoiceChannelState::None => {
            turto_say(ctx, BotNotInVoiceChannel).await?;
            return Ok(());
        }
        VoiceChannelState::Same(channel) => channel,
    };

    let Some(call) = songbird::get(ctx.serenity_context())
        .await
        .unwrap()
        .get(guild_id)
    else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // The votes belong to the song that is playing, so they are read off the playing
    // entry -- and are gone with it when the next song starts.
    let Some((play_state, skipped)) =
        ctx.data()
            .playing
            .write()
            .await
            .get_mut(&guild_id)
            .map(|playing| {
                let vote = vote::cast(
                    &mut playing.skip_votes,
                    user_id,
                    playing.ytdlfile.requester(),
                    &listeners(ctx, bot_channel, bot_id),
                );
                (vote, playing.ytdlfile.clone())
            })
    else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    match play_state {
        vote::SkipVote::Skip => (),
        vote::SkipVote::Counted { votes, needed } => {
            tracing::info!(votes, needed, "skip vote counted");
            turto_say(ctx, SkipVote { votes, needed }).await?;
            return Ok(());
        }
        vote::SkipVote::AlreadyVoted { .. } => {
            tracing::info!("already voted to skip");
            turto_say(ctx, AlreadyVoted).await?;
            return Ok(());
        }
    }

    {
        let mut call = call.lock().await;
        call.stop();
    }

    tracing::info!("skip success");

    ctx.defer().await?;

    // A live stream behind an empty queue is not a quiet channel to leave.
    let live = skipped.is_live();

    let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
    // A skipped song counts as played, so `/back` right after a skip returns to it.
    crate::models::guild::data::push_history(&mut guild_data.history, skipped);
    let next = guild_data.playlist.pop_front();
    drop(guild_data);
    crate::db::persist(ctx.data(), guild_id).await;

    if let Some(next) = next {
        tracing::info!(next = next.url(), "play next");

        let metadata = player::play_track(PlayContext::try_from(ctx)?, call, next).await?;

        let resp = create_playing_embed(ctx, Some(PlayState::Skip), &metadata);
        ctx.send(CreateReply::default().embed(resp)).await?;
    } else {
        let auto_leave = ctx
            .data()
            .guilds
            .entry(guild_id)
            .or_default()
            .config
            .auto_leave;
        if auto_leave.leaves_on_empty_queue() {
            // The same idle wait as a track that ended on its own: an empty queue leaves
            // the channel after the idle time, not at once.
            let play = PlayContext::try_from(ctx)?;
            play.idle.schedule(&play, call, live).await;
        }
        turto_say(ctx, Skip { title: None }).await?;
    }

    Ok(())
}

/// The non-bot members of the bot's channel, read from the cache: they are the people
/// whose votes a skip needs, and whose requests [`removeabsent`] keeps.
///
/// A voice state sent with `GUILD_CREATE` carries no member object, so the bot flag is
/// taken from the cached member when there is one and from the cached user otherwise.
/// A user nobody knows yet counts as a person, since dropping it would shrink the
/// channel below what it really is.
pub(crate) fn listeners(ctx: Context<'_>, channel: ChannelId, bot_id: UserId) -> HashSet<UserId> {
    ctx.guild()
        .map(|guild| {
            guild
                .voice_states
                .iter()
                .filter(|(_, voice_state)| voice_state.channel_id == Some(channel))
                .filter(|(user_id, _)| **user_id != bot_id)
                .filter(|(user_id, voice_state)| match &voice_state.member {
                    Some(member) => !member.user.bot,
                    None => ctx.cache().user(*user_id).is_none_or(|user| !user.bot),
                })
                .map(|(user_id, _)| *user_id)
                .collect()
        })
        .unwrap_or_default()
}
