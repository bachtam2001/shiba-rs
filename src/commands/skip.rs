use crate::{
    message::TurtoMessageKind::{
        AlreadyVoted, BotNotInVoiceChannel, DifferentVoiceChannel, NotPlaying, Skip, SkipVote,
    },
    models::{
        alias::Context,
        error::CommandError,
        guild::{data::GuildData, repeat::RepeatMode},
        playing::PlayState,
    },
    player::{AfterEnd, PlayContext, follow_stop, vote},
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

    // The queue decision a song that ended on its own makes, so skipping the last song is
    // followed by autoplay and the idle countdown just like an ending is: the skipped song
    // counts as played for `/back`, and the next one plays. Skipping is not repeating a
    // song, so a single-song repeat still moves on to the queue -- only a repeating queue
    // puts the song back when nothing else is left.
    let outcome = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        // Split into its own fields, so the queue and the history are one borrow each.
        let GuildData {
            playlist,
            history,
            config,
            ..
        } = &mut *guild_data;

        let repeat = match config.repeat {
            RepeatMode::Queue => RepeatMode::Queue,
            _ => RepeatMode::Off,
        };
        playlist.after_end(repeat, &skipped, history)
    };
    crate::db::persist(ctx.data(), guild_id).await;

    let mut replaying = false;
    let next = match outcome {
        AfterEnd::Replay(_) => {
            replaying = true;
            Some(skipped.clone())
        }
        AfterEnd::Next(next) => Some(next),
        AfterEnd::Nothing => None,
    };

    // A repeated song is the same listening going on, so it is not remembered as played.
    let mut play = PlayContext::try_from(ctx)?;
    play.listening = !replaying;

    // The same step an ending runs, so the entry of the skipped song goes and the idle
    // countdown is scheduled when nothing follows it.
    match follow_stop(play, call, skipped.clone(), next).await? {
        Some(metadata) => {
            tracing::info!("a song plays on after the skip");

            let resp = create_playing_embed(ctx, Some(PlayState::Skip), &metadata);
            ctx.send(CreateReply::default().embed(resp)).await?;
        }
        None => {
            turto_say(ctx, Skip { title: None }).await?;
        }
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
