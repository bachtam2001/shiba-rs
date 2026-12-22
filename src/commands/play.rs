// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]

use crate::{
    message::TurtoMessageKind::{
        DifferentVoiceChannel, InvalidUrl, NoFfmpeg, UserNotInVoiceChannel,
    },
    models::{alias::Context, error::CommandError, guild::data::push_history, playing::PlayState},
    player::{self, PlayContext},
    turto_command,
    utils::{
        create_playing_embed,
        guild::{GuildUtil, VoiceChannelState},
        join_voice_channel,
        queue::{QueueType, enqueue, enqueue_track},
        turto_say,
    },
    ytdl::{YouTubeDl, YouTubeDlError, live, query::resolve},
};
use poise::CreateReply;
use songbird::tracks::PlayMode;
use tracing::{Span, instrument};

#[turto_command(
    short = "Start playback.",
    long = "Start playback. If turto is not in another voice channel, it will join your current one. Depending on the situation, there are several possibilities:\n\
            1. If `url` is provided, it will interrupt the currently playing item, and start playing it. Supported sources include YouTube, Bilibili videos and Soundcloud music (you can try other platform, as long as it's supported by yt-dlp).\n\
            2. If no `url` is provided and there is a paused item, it will resume playing that item.\n\
            3. If no `url` is provided and there is no paused item, it will start playing the playlist from the beginning."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("p", "resume"))]
#[instrument(
    name = "play",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(query)
)]
pub async fn play(
    ctx: Context<'_>,
    #[description = "Optional, the link to what you want to play"]
    #[rename = "url"]
    #[rest]
    query: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoke");

    let Some(call) = voice_call(ctx).await? else {
        return Ok(());
    };
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let data = ctx.data();

    if let Some(query) = query {
        return start_or_queue(ctx, call, &query).await;
    } else {
        // If no url provided, check if there is a paused track or there is any song in
        // the playlist. Clone out and release the guard before awaiting: `playing` is
        // one map shared by every guild, and holding it read-locked across a Discord
        // round-trip blocks the write `player::play_track` needs to start a track
        // anywhere.
        let current = data
            .playing
            .read()
            .await
            .get(&guild_id)
            .map(|playing| (playing.ytdlfile.clone(), playing.track_handle.clone()));

        if let Some((ytdlfile, track_handle)) = current
            && let Ok(current_track_state) = track_handle.get_info().await
            && current_track_state.playing == PlayMode::Pause
        {
            // If there is a paused song then play it
            track_handle.play()?;

            let metadata = ytdlfile.fetch_metadata().await?;

            tracing::info!(url = ytdlfile.url(), "resume");

            let resp = create_playing_embed(ctx, Some(PlayState::Play), &metadata);
            ctx.send(CreateReply::default().embed(resp)).await?;

            return Ok(());
        }

        ctx.defer().await?;

        let mut guild_data = data.guilds.entry(guild_id).or_default();
        let next = guild_data.playlist.pop_front();
        drop(guild_data);
        crate::db::persist(data, guild_id).await;

        if let Some(next) = next {
            tracing::info!(url = next.url(), "play first item in playlist");

            let metadata = player::play_track(PlayContext::try_from(ctx)?, call, next).await?;

            let resp = create_playing_embed(ctx, Some(PlayState::Play), &metadata);
            ctx.send(CreateReply::default().embed(resp)).await?;
        } else {
            // if the playlist is empty
            turto_say(ctx, InvalidUrl(None)).await?;
        }
    }

    Ok(())
}

/// The voice connection to play through: the caller's channel, joined when the bot is
/// not in one. Replies and returns `None` when the caller is not in voice, or the bot
/// is busy in another channel. Shared by `/play`, `/radio` and `/search`.
pub(crate) async fn voice_call(
    ctx: Context<'_>,
) -> Result<Option<std::sync::Arc<tokio::sync::Mutex<songbird::Call>>>, CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let bot_id = ctx.cache().current_user().id;
    let user_id = ctx.author().id;
    let vc_stat = ctx
        .guild()
        .ok_or(CommandError::GuildOnly)?
        .cmp_voice_channel(&bot_id, &user_id);

    let call = match vc_stat {
        VoiceChannelState::None | VoiceChannelState::OnlyFirst(_) => {
            turto_say(ctx, UserNotInVoiceChannel).await?;
            return Ok(None);
        }
        VoiceChannelState::Different(bot, _) => {
            turto_say(ctx, DifferentVoiceChannel { bot }).await?;
            return Ok(None);
        }
        VoiceChannelState::OnlySecond(user_vc) => {
            join_voice_channel(ctx, guild_id, user_vc).await?
        }
        VoiceChannelState::Same(_) => songbird::get(ctx.serenity_context())
            .await
            .unwrap()
            .get(guild_id)
            .ok_or(CommandError::InvalidOperation {
                cause: "no valid connection found, you may need to disconnect the bot manually and retry",
            })?,
    };

    Ok(Some(call))
}

/// Play `query` at once when nothing is playing, else add it to the end of the queue,
/// as `/play <song>` does. Shared by `/play` and the `/search` pick.
pub(crate) async fn start_or_queue(
    ctx: Context<'_>,
    call: std::sync::Arc<tokio::sync::Mutex<songbird::Call>>,
    query: &str,
) -> Result<(), CommandError> {
    // A song name is searched for, so the reply is deferred before the lookup.
    ctx.defer().await?;

    let Some(url) = resolve(query).await.map_err(YouTubeDlError::from)? else {
        turto_say(ctx, InvalidUrl(Some(query))).await?;
        return Ok(());
    };

    if is_playing(ctx).await? {
        return enqueue(ctx, url, QueueType::Back).await;
    }

    play_now(ctx, call, YouTubeDl::new(url)).await
}

/// Play `track` right away in place of whatever is playing: a `/radio` station. The queue
/// is left as it was, and what was interrupted is what `/back` returns to.
pub(crate) async fn switch_to(
    ctx: Context<'_>,
    call: std::sync::Arc<tokio::sync::Mutex<songbird::Call>>,
    track: YouTubeDl,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let data = ctx.data();

    // The clip of a guessing round is not a song to switch away from.
    if data.games.read().await.contains_key(&guild_id) {
        return enqueue_track(ctx, track, QueueType::Back).await;
    }

    let interrupted = data
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.ytdlfile.clone());
    if let Some(interrupted) = interrupted {
        let mut guild_data = data.guilds.entry(guild_id).or_default();
        push_history(&mut guild_data.history, interrupted);
    }

    play_now(ctx, call, track).await
}

/// Is a song playing (or paused) here? A new one then joins the end of the queue instead
/// of interrupting it.
async fn is_playing(ctx: Context<'_>) -> Result<bool, CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone the handle out: `playing` is one map shared
    // by every guild, and the read lock must not be held across the `get_info`
    // round-trip.
    let track = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.track_handle.clone());

    Ok(match track {
        Some(handle) => matches!(
            handle.get_info().await.map(|info| info.playing),
            Ok(PlayMode::Play | PlayMode::Pause)
        ),
        None => false,
    })
}

/// Start `track` right away, asked for by the caller.
async fn play_now(
    ctx: Context<'_>,
    call: std::sync::Arc<tokio::sync::Mutex<songbird::Call>>,
    track: YouTubeDl,
) -> Result<(), CommandError> {
    let ytdlfile = track.requested_by(ctx.author().id);

    // A live source is decoded by ffmpeg, and the only useful reply about that is
    // before anything starts: check it against the metadata the extract already has.
    let meta = ytdlfile.fetch_metadata().await?;
    if live::is_live(&meta) && !live::ffmpeg_available() {
        turto_say(ctx, NoFfmpeg).await?;
        return Ok(());
    }

    player::play_track(PlayContext::try_from(ctx)?, call, ytdlfile).await?;

    tracing::info!("play success");

    let embed = create_playing_embed(ctx, Some(PlayState::Play), &meta);
    ctx.send(CreateReply::default().embed(embed)).await?;
    Ok(())
}
