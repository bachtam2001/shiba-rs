use crate::{
    message::TurtoMessageKind::{
        AlreadyVoted, BotNotInVoiceChannel, DifferentVoiceChannel, InvalidRemove, NotPlaying, Skip,
        SkipVote,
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

    // A live stream behind an empty queue is not a quiet channel to leave.
    let live = skipped.is_live();

    // The items before `position` are the ones being skipped over; the one at
    // `position` is what plays next.
    let next = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        // The song cut off counts as played, so `/back` returns to it.
        crate::models::guild::data::push_history(&mut guild_data.history, skipped);

        let dropped = guild_data.playlist.drain(..position - 1).len();
        tracing::info!(dropped, "dropped the songs before the position");

        guild_data.playlist.pop_front()
    };
    crate::db::persist(ctx.data(), guild_id).await;

    if let Some(next) = next {
        tracing::info!(url = next.url(), "play the song at the position");

        let metadata = player::play_track(PlayContext::try_from(ctx)?, call, next).await?;

        ctx.send(CreateReply::default().embed(create_playing_embed(
            ctx,
            Some(PlayState::Skip),
            &metadata,
        )))
        .await?;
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
