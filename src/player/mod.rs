//! Trigger-agnostic playback operations.
//!
//! The domain layer between the entry points that *cause* work (slash commands,
//! songbird track events, the voice-state handler, cron jobs) and the `ytdl`
//! byte plumbing. Every operation here -- [`play_track`], [`advance`],
//! [`leave`] -- runs the same regardless of what triggered it, so the same track
//! is traced identically whether a user or an auto-advance started it. Each entry
//! point opens its own root span (`command`, `track_end`, `voice_update`, `job`);
//! the spans these functions open carry the domain identity (guild, url) beneath
//! it. (Queue prefetch is coupled to the mutation itself in
//! [`Playlist`](crate::models::playlist::Playlist).)

use crate::{
    game::Games,
    handlers::{track_end::TrackEndHandler, track_error::TrackErrorHandler},
    models::{
        alias::Context,
        error::CommandError,
        guild::{Guilds, data::push_history},
        playing::Playing,
    },
    player::idle::IdleLeaves,
    ytdl::{YouTubeDl, YouTubeDlError, YouTubeDlMetadata},
};
use serenity::all::GuildId;
use songbird::{Call, Event, TrackEvent, input::Input, tracks::Track};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use tokio::sync::{Mutex, RwLock};
use tracing::{Instrument, instrument};

pub mod autoplay;
pub mod idle;
pub mod vote;

/// Start streaming `ytdlfile` on `call`, returning its metadata -- used by the
/// command paths to render the "now playing" reply, ignored by the autonomous ones.
///
/// The one way to start a track, whatever the trigger. [`YouTubeDl::play`] attaches
/// to the track's tail, so playback starts on the first bytes whether the queue had
/// already warmed it or not -- it never waits for a whole download.
#[instrument(name = "play_track", skip_all, fields(guild = %ctx.guild_id, url = %ytdlfile.url()))]
pub async fn play_track(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    ytdlfile: YouTubeDl,
) -> Result<Arc<YouTubeDlMetadata>, YouTubeDlError> {
    tracing::info!("streaming track");
    let (meta, input) = ytdlfile.play().await?;
    tokio::spawn(spawn_playback(ctx, call, input, ytdlfile).in_current_span());

    Ok(meta)
}

/// Wire an opened `input` into songbird: stop whatever is playing, start the new
/// track, register the end/error handlers, and record it as the guild's current
/// track.
async fn spawn_playback(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    input: Input,
    ytdlfile: YouTubeDl,
) {
    // Whatever starts playing ends the idle countdown, which only leaves while the
    // channel has been quiet for [`idle::IDLE_LEAVE`].
    ctx.idle.cancel(ctx.guild_id).await;

    let volume = ctx.data.entry(ctx.guild_id).or_default().config.volume;
    let track = Track::from(input).volume(*volume);
    let track_handle = {
        let mut call = call.lock().await;
        call.stop();
        call.play_only(track)
    };

    let track_end_handler = TrackEndHandler {
        ctx: ctx.clone(),
        call,
        ytdl_file: ytdlfile.clone(),
    };

    // these are infallible since it only returns Err when Event::Core
    track_handle
        .add_event(Event::Track(TrackEvent::End), track_end_handler)
        .unwrap();
    track_handle
        .add_event(Event::Track(TrackEvent::Error), TrackErrorHandler)
        .unwrap();

    {
        let mut guilds_playing = ctx.playing.write().await;
        guilds_playing.insert(
            ctx.guild_id,
            Playing {
                track_handle,
                ytdlfile,
                // The votes are those of this song only, so they start empty.
                skip_votes: HashSet::new(),
            },
        );
    }
}

/// Decide what plays after a track ends: repeat the current track, advance to the next
/// queued one, carry on from the YouTube mix when autoplay is on, or auto-leave an empty
/// queue. Called by the `track_end` trigger, so the queue policy lives here rather than in
/// the event handler. In that order: repeat beats autoplay, and autoplay beats auto-leave.
#[instrument(name = "advance", skip_all, fields(guild = %ctx.guild_id))]
pub async fn advance(ctx: PlayContext, call: Arc<Mutex<Call>>, current: YouTubeDl) {
    let mut guild_data = ctx.data.entry(ctx.guild_id).or_default();
    let repeat = guild_data.config.repeat;
    let auto_leave = guild_data.config.auto_leave;
    let autoplay = guild_data.config.autoplay;
    let next = if repeat {
        None
    } else {
        guild_data.playlist.pop_front()
    };

    // A song that ended is remembered, before the next one starts, so `/back` can go
    // back to it and so autoplay does not play it again. Repeating is not an ending: the
    // same song plays again.
    if !repeat {
        push_history(&mut guild_data.history, current.clone());
    }

    // Autoplay compares a mix against what has been played. The ids are read under this
    // guard, which is dropped before anything is awaited.
    let recent = if autoplay {
        autoplay::recent_ids(guild_data.history.iter())
    } else {
        HashSet::new()
    };
    drop(guild_data);

    // Only a real advance empties a slot in the queue; repeating leaves it as it was.
    if !repeat {
        crate::db::persist_pool(&ctx.db, &ctx.data, ctx.guild_id).await;
    }

    // The returned metadata is discarded: there is no reply to render on an
    // autonomous advance.
    if repeat {
        tracing::info!("repeating current track");
        if let Err(err) = play_track(ctx, call, current).await {
            tracing::warn!(error = %err, "failed to repeat track");
        }
        return;
    }

    if let Some(next) = next {
        tracing::info!(url = next.url(), "advancing to next track");
        if let Err(err) = play_track(ctx, call, next).await {
            tracing::warn!(error = %err, "failed to advance to next track");
        }
        return;
    }

    // An empty queue is not the end while autoplay is on: the next song comes from the mix
    // of the one that ended. A mix that cannot be read, or one that has nothing left, falls
    // through to the auto-leave decision instead.
    if autoplay {
        match autoplay::next(&current, &recent).await {
            Ok(Some(track)) => {
                if let Err(err) = play_track(ctx.clone(), call.clone(), track).await {
                    tracing::warn!(error = %err, "failed to play an autoplay track");
                }
                return;
            }
            Ok(None) => tracing::info!("autoplay has nothing left to play"),
            Err(err) => tracing::warn!(error = %err, "the autoplay mix could not be read"),
        }
    }

    // Nothing follows the song that ended, so it is no longer playing. Its entry goes,
    // or the idle countdown would find it still there and never leave. Only that song's
    // entry: a `/play` in the meantime has put a new one in its place.
    {
        let mut playing = ctx.playing.write().await;
        if playing
            .get(&ctx.guild_id)
            .is_some_and(|p| p.ytdlfile.url() == current.url())
        {
            playing.remove(&ctx.guild_id);
        }
    }

    if auto_leave.leaves_on_empty_queue() {
        // Shiba waited three minutes with an empty queue before leaving, and the wait ends
        // as soon as a song starts. A live stream behind an empty queue is not a quiet
        // channel, so it stays; neither does a server with a game running.
        tracing::info!("queue empty; waiting out the idle time before leaving");
        ctx.idle.schedule(&ctx, call, current.is_live()).await;
    }
}

/// Leave the voice channel on an autonomous trigger (queue drained, channel
/// emptied). Takes an already-locked [`Call`] so the caller's emptiness check and
/// the leave happen under one lock. Logs a failure rather than propagating it --
/// there is no command to report back to; the command-path leave keeps its `?`.
#[instrument(name = "leave", skip_all, fields(guild = %guild_id))]
pub async fn leave(call: &mut Call, guild_id: GuildId) {
    let channel = call.current_channel();
    if let Err(err) = call.leave().await {
        tracing::error!(error = %err, ?channel, "failed to leave voice channel");
    } else {
        tracing::info!("left voice channel");
    }
}

/// The slice of shared guild state a playback operation needs, decoupled from the
/// poise command [`Context`] so the autonomous triggers can build one too.
#[derive(Clone)]
pub struct PlayContext {
    pub guild_id: GuildId,
    pub data: Arc<Guilds>,
    pub playing: Arc<RwLock<HashMap<GuildId, Playing>>>,
    /// The database, for the write every queue change is followed by.
    pub db: sqlx::sqlite::SqlitePool,
    /// The running game of guess the song, which keeps its server in a voice channel.
    pub games: Games,
    /// The idle countdowns, cancelled by everything that starts playback.
    pub idle: IdleLeaves,
}

impl TryFrom<Context<'_>> for PlayContext {
    type Error = CommandError;

    fn try_from(value: Context<'_>) -> Result<Self, Self::Error> {
        let guild_id = value.guild_id().ok_or(CommandError::GuildOnly)?;
        Ok(Self {
            guild_id,
            data: value.data().guilds.clone(),
            playing: value.data().playing.clone(),
            db: value.data().db.clone(),
            games: value.data().games.clone(),
            idle: value.data().idle.clone(),
        })
    }
}
