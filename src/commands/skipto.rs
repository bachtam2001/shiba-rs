use crate::{
    message::TurtoMessageKind::{
        AlreadyVoted, BotNotInVoiceChannel, DifferentVoiceChannel, InvalidRemove, NotPlaying, Skip,
        SkipVote,
    },
    models::{
        alias::Context,
        error::CommandError,
        guild::{
            data::{GuildData, push_history},
            repeat::RepeatMode,
        },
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
    short = "Play the song at a position in the queue.",
    long = "Play the item at position `position` in the queue, dropping the items before it. It goes through the same skip vote as `/skip`: the requester of the current song plays it at once, anyone else votes."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "skipto",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none()),
    fields(position)
)]
pub async fn skipto(
    ctx: Context<'_>,
    #[description = "Which item of the queue to play, counted from 1"]
    #[min = 1]
    position: usize,
) -> Result<(), CommandError> {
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

    // `position` counts the items that come after the one that is playing, so the last
    // useful position is one past the queue: it skips the current song and plays
    // whatever comes next.
    let length = ctx
        .data()
        .guilds
        .get(&guild_id)
        .map_or(0, |entry| entry.playlist.len());

    if position > length + 1 {
        tracing::info!(position, length, "the position is past the queue");
        turto_say(ctx, InvalidRemove { length }).await?;
        return Ok(());
    }

    // Skipping to another song is skipping this one, so the same vote decides it -- and
    // the songs before `position` are dropped only once the vote goes through.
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

    ctx.defer().await?;

    // The items before `position` are the ones being skipped over; the one at `position` is
    // what plays next. The length was read before the vote, so the queue may have shrunk
    // since -- a `/clear` in the meantime -- and only what is there is drained.
    let (outcome, dropped) = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        // Split into its own fields, so the queue and the history are one borrow each.
        let GuildData {
            playlist,
            history,
            config,
            ..
        } = &mut *guild_data;

        // The song cut off counts as played, so `/back` returns to it.
        push_history(history, skipped.clone());

        let repeat = match config.repeat {
            RepeatMode::Queue => RepeatMode::Queue,
            _ => RepeatMode::Off,
        };
        let limit = skip_over(playlist.len(), position);
        let dropped = playlist.drain(..limit).len();

        (playlist.after_end(repeat, &skipped, history), dropped)
    };
    tracing::info!(dropped, "dropped the songs before the position");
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

    // The same step an ending runs, so the entry of the song skipped to is taken out and
    // the idle countdown is scheduled when nothing follows it.
    match follow_stop(play, call, skipped.clone(), next).await? {
        Some(metadata) => {
            tracing::info!(url = metadata.url, "the song at the position plays");

            ctx.send(CreateReply::default().embed(create_playing_embed(
                ctx,
                Some(PlayState::Skip),
                &metadata,
            )))
            .await?;
        }
        None => {
            turto_say(ctx, Skip { title: None }).await?;
        }
    }

    Ok(())
}

/// The non-bot members of the bot's channel, read from the cache: they are the people
/// whose votes a skip needs, exactly as `/skip` counts them.
fn listeners(ctx: Context<'_>, channel: ChannelId, bot_id: UserId) -> HashSet<UserId> {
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

/// How many items of the queue are skipped over to reach `position`: the ones before it,
/// clamped to what the queue holds. The length was read before the skip vote and the queue
/// may have shrunk since, so an over-long range drops what is there instead of panicking.
fn skip_over(len: usize, position: usize) -> usize {
    len.min(position.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::skip_over;

    /// `/skipto 2` plays the second song of the queue and drops the one before it; a
    /// position past the queue drops nothing extra when the queue shrank meanwhile.
    #[test]
    fn the_songs_before_the_position_are_dropped_but_never_more_than_there_are() {
        assert_eq!(skip_over(3, 1), 0, "the song that plays is not dropped");
        assert_eq!(skip_over(3, 2), 1);
        assert_eq!(skip_over(3, 4), 3, "the whole queue is skipped over");
        assert_eq!(skip_over(0, 1), 0, "an empty queue has nothing to drop");
        assert_eq!(skip_over(0, 4), 0);
    }
}
