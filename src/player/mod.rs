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
        guild::{Guilds, data::push_history, repeat::RepeatMode},
        playing::Playing,
        stats,
    },
    player::idle::IdleLeaves,
    ytdl::{YouTubeDl, YouTubeDlError, YouTubeDlMetadata},
};
use chrono::Utc;
use serenity::all::GuildId;
use songbird::{Call, Event, TrackEvent, input::Input, tracks::Track};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};
use tokio::sync::{Mutex, RwLock};
use tracing::{error, instrument};

pub mod autoplay;
pub mod filters;
pub mod idle;
pub mod vote;

/// Start streaming `ytdlfile` on `call`, returning its metadata -- used by the
/// command paths to render the "now playing" reply, ignored by the autonomous ones.
///
/// The one way to start a track, whatever the trigger. [`YouTubeDl::play`] attaches
/// to the track's tail, so playback starts on the first bytes whether the queue had
/// already warmed it or not -- it never waits for a whole download. The audio effects the
/// server has on are part of it, so the chain is whatever this server turned on.
#[instrument(name = "play_track", skip_all, fields(guild = %ctx.guild_id, url = %ytdlfile.url()))]
pub async fn play_track(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    ytdlfile: YouTubeDl,
) -> Result<Arc<YouTubeDlMetadata>, YouTubeDlError> {
    play_from(ctx, call, ytdlfile, None).await
}

/// Start `ytdlfile` from a position in its own source, in seconds.
///
/// What a filter change does with the song that is playing: the position a listener has
/// reached is a point in the played audio, and the chain plays that point out of a different
/// place in the file, so the two are converted before the track is started again.
#[instrument(name = "play_from", skip_all, fields(guild = %ctx.guild_id, url = %ytdlfile.url(), start))]
pub async fn play_from(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    ytdlfile: YouTubeDl,
    start: Option<f64>,
) -> Result<Arc<YouTubeDlMetadata>, YouTubeDlError> {
    tracing::info!("streaming track");

    // The effects are read under this guard and dropped before anything is awaited: the
    // queue is one map every guild shares, and an extract held under it blocks the write
    // every other guild's command makes.
    let filters = ctx.data.entry(ctx.guild_id).or_default().filters.clone();

    let (meta, input) = ytdlfile.play_with(&filters, start).await?;

    // A song that starts is a song somebody is listening to, so it is remembered for
    // `>topsongs` and `/profile`. The write is spawned, so playback never waits on SQLite,
    // and a failed row is logged rather than made to fail the command. A restart at a
    // position (a seek or an effect change with effects on, `/replay`) is the same play
    // going on, so only a start from the top counts.
    if ctx.listening && start.is_none() {
        let play = stats::Play {
            at: Utc::now().timestamp(),
            // The watch page, not a signed link that dies within hours.
            url: meta
                .webpage_url
                .as_deref()
                .filter(|url| !url.is_empty())
                .unwrap_or_else(|| ytdlfile.url())
                .to_owned(),
            title: meta
                .title
                .as_deref()
                .filter(|title| !title.is_empty())
                .or_else(|| ytdlfile.title())
                .unwrap_or_default()
                .to_owned(),
            requester: ytdlfile.requester(),
            // A live stream has no length, so nothing is counted for it.
            secs: stats::played_secs(meta.duration),
        };

        log_play(&ctx, play);
    }

    // With effects on (or a live stream) ffmpeg starts at `start`, so the track begins
    // there. Otherwise the plain stream starts at the top and is sought to `start`, and
    // its own position is song time.
    let through_ffmpeg =
        filters::ffmpeg_chain(&filters).is_some() || crate::ytdl::live::is_live(&meta);
    let (source_start, seek_after) = if through_ffmpeg {
        (start.unwrap_or_default(), None)
    } else {
        (0.0, start.filter(|at| *at > 0.0))
    };

    // The wiring is awaited, so this returns only once the song is the one in `playing`:
    // a caller that starts a clip and reads `playing` right after -- the guess game's
    // seek -- finds the track that really plays and not the previous one, and two plays
    // started in quick succession do not both find the map empty.
    start_track(ctx, call, input, ytdlfile, source_start, seek_after).await;

    Ok(meta)
}

/// Write one started song into `plays` on its own task, so playback is never held up by it.
fn log_play(ctx: &PlayContext, play: stats::Play) {
    let db = ctx.db.clone();
    let guild = ctx.guild_id;

    tokio::spawn(async move {
        if let Err(error) = stats::log_play(&db, guild, &play).await {
            error!(error = ?error, guild = %guild, "failed to remember a played song");
        }
    });
}

/// Wire an opened `input` into songbird: stop whatever is playing, start the new
/// track, register the end/error handlers, and record it as the guild's current
/// track.
///
/// Both guards are taken in turn and never nested: the `Call` lock is released before
/// the `playing` lock is taken, so no other server's command waits on this one while the
/// track is started.
async fn start_track(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    input: Input,
    ytdlfile: YouTubeDl,
    source_start: f64,
    seek_after: Option<f64>,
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

    // A plain stream ignores the start ffmpeg would take, so it is sought once playing.
    // A failed seek leaves the song playing from the top.
    if let Some(at) = seek_after
        && let Err(error) = track_handle
            .seek_async(std::time::Duration::from_secs_f64(at))
            .await
    {
        tracing::warn!(error = ?error, "a started track was not sought to its start");
    }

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
                source_start,
            },
        );
    }
}

/// Decide what plays after a track ends: repeat the current track, advance to the next
/// queued one, carry on from the YouTube mix when autoplay is on, or auto-leave an empty
/// queue. Called by the `track_end` trigger, so the queue policy lives here rather than in
/// the event handler. In that order: repeat beats autoplay, and autoplay beats auto-leave.
///
/// What follows is started by [`follow_stop`], the same step `/skip` and `/skipto` run, so
/// a song that ends and a song that is skipped off leave the channel the same way.
#[instrument(name = "advance", skip_all, fields(guild = %ctx.guild_id))]
pub async fn advance(ctx: PlayContext, call: Arc<Mutex<Call>>, current: YouTubeDl) {
    // A game of guess the song runs here: the clip a round plays is not a song that ends
    // the queue, so its own end (a short song running past its clip) changes nothing.
    if game_runs(&ctx.games, ctx.guild_id).await {
        tracing::debug!("a game runs, so the end of a clip moves nothing");
        return;
    }

    // One guard does every change the ending makes to the queue and the history, and is
    // dropped before anything is awaited.
    let (outcome, changed) = {
        let mut guild_data = ctx.data.entry(ctx.guild_id).or_default();

        let outcome = guild_data.after_end(&current);
        // Whether the row has to follow the memory is the question the pure
        // [`queue_changed`] answers.
        let changed = queue_changed(guild_data.config.repeat, &outcome);

        (outcome, changed)
    };

    if changed {
        crate::db::persist_pool(&ctx.db, &ctx.data, ctx.guild_id).await;
    }

    let mut replaying = false;
    let next = match outcome {
        // Repeating is not an ending: the same song plays again.
        AfterEnd::Replay(_) => {
            tracing::info!("repeating current track");
            replaying = true;
            Some(current.clone())
        }
        AfterEnd::Next(next) => {
            tracing::info!(url = next.url(), "advancing to next track");
            Some(next)
        }
        AfterEnd::Nothing => None,
    };

    // A repeated song is the same listening going on, so it is not remembered as played.
    let mut play = ctx.clone();
    play.listening = !replaying;

    // The metadata of the song that follows is discarded: there is no reply to render on an
    // autonomous advance.
    if let Err(err) = follow_stop(play, call, current.clone(), next).await {
        tracing::warn!(error = %err, "the song after the one that ended did not start");
    }
}

/// Start whatever follows a song that stopped playing -- it ended on its own, was skipped,
/// or was skipped to -- on the server's own settings.
///
/// The entry the stopped song left in `playing` goes first, so a skip of the last song is
/// followed by the same idle countdown as a song that ended. It is taken out only while it
/// is still that song's entry: a `/play` started while this ending was deciding has put a
/// song of its own in, and that is what plays now, so nothing else starts.
///
/// In that order: the song the queue offers, then the YouTube mix under autoplay, then the
/// auto-leave countdown. `Ok(None)` when nothing plays.
#[instrument(name = "follow_stop", skip_all, fields(guild = %ctx.guild_id))]
pub async fn follow_stop(
    ctx: PlayContext,
    call: Arc<Mutex<Call>>,
    ended: YouTubeDl,
    next: Option<YouTubeDl>,
) -> Result<Option<Arc<YouTubeDlMetadata>>, YouTubeDlError> {
    // Every guard here is taken, dropped, and taken again: `playing`, `data` and the
    // autoplay mix are never held across one another.
    let held = {
        let playing = ctx.playing.read().await;
        playing
            .get(&ctx.guild_id)
            .map(|playing| playing.ytdlfile.url().to_owned())
    };

    if !still_the_one(held.as_deref(), ended.url()) {
        tracing::info!("another song started meanwhile, so this ending stops here");
        return Ok(None);
    }

    // Nothing follows the song that stopped, so it is no longer playing. Its entry goes,
    // or the idle countdown would find it still there and never leave.
    drop_playing(&ctx, &ended).await;

    if let Some(next) = next {
        let started = play_track(ctx, call, next).await?;
        return Ok(Some(started));
    }

    // The settings the empty queue is decided by are read under this guard, dropped before
    // anything is awaited. The mix is compared against the songs played so far, whose ids
    // come out of it with the guard.
    let (auto_leave, autoplay, recent) = {
        let guild_data = ctx.data.entry(ctx.guild_id).or_default();
        let auto_leave = guild_data.config.auto_leave;
        let autoplay = guild_data.config.autoplay;
        let recent = if autoplay {
            autoplay::recent_ids(guild_data.history.iter())
        } else {
            HashSet::new()
        };

        (auto_leave, autoplay, recent)
    };

    // An empty queue is not the end while autoplay is on: the next song comes from the mix
    // of the one that stopped. A mix that cannot be read, or one that has nothing left, falls
    // through to the auto-leave decision instead.
    if autoplay {
        match autoplay::next(&ended, &recent).await {
            Ok(Some(track)) => {
                let started = play_track(ctx.clone(), call.clone(), track).await?;
                return Ok(Some(started));
            }
            Ok(None) => tracing::info!("autoplay has nothing left to play"),
            Err(err) => tracing::warn!(error = %err, "the autoplay mix could not be read"),
        }
    }

    if auto_leave.leaves_on_empty_queue() {
        // Shiba waited three minutes with an empty queue before leaving, and the wait ends
        // as soon as a song starts. A live stream behind an empty queue is not a quiet
        // channel, so it stays; neither does a server with a game running.
        tracing::info!("queue empty; waiting out the idle time before leaving");
        ctx.idle.schedule(&ctx, call, ended.is_live()).await;
    }

    Ok(None)
}

/// Whether an ending moves the queue, so the server's row has to follow the memory.
///
/// Repeating a single song is not an ending: the queue and the history stay as they were.
/// Anything else takes a song out of the queue -- and, when the whole queue repeats over an
/// empty queue, puts the finished song back in it -- so the row follows the memory even
/// when the outcome is a replay.
fn queue_changed(mode: RepeatMode, outcome: &AfterEnd) -> bool {
    !(mode == RepeatMode::Song && matches!(outcome, AfterEnd::Replay(_)))
}

/// Whether the entry `playing` holds is still the song that stopped, or nothing at all.
///
/// A `/play` while an autoplay extract was running has already put a song of its own in,
/// so an ending that started before it must leave it alone rather than stop it.
fn still_the_one(held: Option<&str>, stopped: &str) -> bool {
    held.is_none_or(|url| url == stopped)
}

/// Take the playing entry of a stopped song out, and only it: an entry a later `/play`
/// put in stays.
async fn drop_playing(ctx: &PlayContext, stopped: &YouTubeDl) {
    let mut playing = ctx.playing.write().await;
    if playing
        .get(&ctx.guild_id)
        .is_some_and(|playing| playing.ytdlfile.url() == stopped.url())
    {
        playing.remove(&ctx.guild_id);
    }
}

/// Whether a game of guess the song runs in this server, so its clips are not the queue.
async fn game_runs(games: &Games, guild_id: GuildId) -> bool {
    games.read().await.contains_key(&guild_id)
}

/// What a finished song leaves behind: a song to play, or nothing to play.
#[derive(Debug)]
pub enum AfterEnd {
    /// The song that just ended plays again.
    Replay(YouTubeDl),
    /// The next song of the queue plays.
    Next(YouTubeDl),
    /// Nothing is left in the queue.
    Nothing,
}

/// The queue and the history after a track ends, and what plays next.
///
/// Repeating a song is not an ending, so nothing is remembered as played and the queue is
/// left alone. Repeating the whole queue is: the song that ended goes back to the end of
/// the queue, and when nothing else is queued it plays again straight away.
///
/// Pure, over the raw [`VecDeque`], so it can be tested without a runtime: the
/// [`Playlist`](crate::models::playlist::Playlist) wrapper runs this and primes whatever
/// lands at the front.
pub fn after_end(
    mode: RepeatMode,
    queue: &mut VecDeque<YouTubeDl>,
    current: &YouTubeDl,
    history: &mut VecDeque<YouTubeDl>,
) -> AfterEnd {
    if mode == RepeatMode::Song {
        return AfterEnd::Replay(current.clone());
    }

    // A song that ended is remembered, before the next one starts, so `/back` can go back
    // to it and so autoplay does not play it again.
    push_history(history, current.clone());

    let next = queue.pop_front();

    if mode == RepeatMode::Queue {
        // The whole queue turns over: the song that ended goes to the back, so it plays
        // again once every other song has.
        queue.push_back(current.clone());

        // Nothing else was queued, so the song that ended is all there is left.
        return match next {
            Some(next) => AfterEnd::Next(next),
            None => AfterEnd::Replay(current.clone()),
        };
    }

    match next {
        Some(next) => AfterEnd::Next(next),
        None => AfterEnd::Nothing,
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
    /// Whether a song started here counts as listening, so it is remembered for
    /// `>topsongs` and `/profile`. A clip of a guess-the-song round is played for the
    /// players to guess, not listened to, so a game turns this off.
    pub listening: bool,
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
            listening: true,
            games: value.data().games.clone(),
            idle: value.data().idle.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AfterEnd, after_end, game_runs, queue_changed, still_the_one};
    use crate::{models::guild::repeat::RepeatMode, ytdl::YouTubeDl};
    use serenity::all::GuildId;
    use std::collections::HashMap;
    use std::collections::VecDeque;

    fn track(name: &str) -> YouTubeDl {
        YouTubeDl::new(format!("https://youtu.be/{name}"))
    }

    fn urls(queue: &VecDeque<YouTubeDl>) -> Vec<String> {
        queue
            .iter()
            .map(YouTubeDl::url)
            .map(str::to_owned)
            .collect()
    }

    /// Repeating a song is not an ending: it is not remembered as played, and the queue
    /// keeps what was in it for the next song.
    #[test]
    fn repeating_a_song_leaves_the_queue_and_history_alone() {
        let current = track("now");
        let mut queue = VecDeque::from([track("next")]);
        let mut history = VecDeque::new();

        let outcome = after_end(RepeatMode::Song, &mut queue, &current, &mut history);

        assert!(
            matches!(outcome, AfterEnd::Replay(_)),
            "the same song plays again"
        );
        assert_eq!(urls(&queue), vec!["https://youtu.be/next"]);
        assert!(history.is_empty(), "a repeated song was not played");
    }

    /// Repeating the whole queue turns the queue over: the song that ended is what comes
    /// back in, at the end, behind everything still queued.
    #[test]
    fn repeating_the_queue_puts_the_finished_song_at_the_end() {
        let current = track("now");
        let mut queue = VecDeque::from([track("next"), track("after")]);
        let mut history = VecDeque::new();

        let outcome = after_end(RepeatMode::Queue, &mut queue, &current, &mut history);

        match outcome {
            AfterEnd::Next(next) => assert_eq!(next.url(), "https://youtu.be/next"),
            other => panic!("expected the queued song, got {other:?}"),
        }
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/after", "https://youtu.be/now"],
            "the finished song is back at the end"
        );
    }

    /// Repeating the whole queue over an empty queue means the song that ended is all
    /// there is, so it plays again rather than ending the session.
    #[test]
    fn repeating_the_queue_over_an_empty_queue_replays_the_song() {
        let current = track("now");
        let mut queue = VecDeque::<YouTubeDl>::new();
        let mut history = VecDeque::new();

        let outcome = after_end(RepeatMode::Queue, &mut queue, &current, &mut history);

        assert!(
            matches!(outcome, AfterEnd::Replay(_)),
            "the only song there is plays again"
        );
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/now"],
            "it is back in the queue"
        );
    }

    /// With nothing repeating, the song that ended is remembered and the next queued one
    /// plays; an empty queue is left empty.
    #[test]
    fn with_nothing_repeating_the_next_song_plays() {
        let current = track("now");
        let mut queue = VecDeque::from([track("next")]);
        let mut history = VecDeque::new();

        let outcome = after_end(RepeatMode::Off, &mut queue, &current, &mut history);

        match outcome {
            AfterEnd::Next(next) => assert_eq!(next.url(), "https://youtu.be/next"),
            other => panic!("expected the queued song, got {other:?}"),
        }
        assert!(queue.is_empty(), "the queue lost the song that plays");
        assert_eq!(
            history.iter().map(YouTubeDl::url).collect::<Vec<_>>(),
            vec!["https://youtu.be/now"],
            "the finished song is remembered"
        );

        match after_end(RepeatMode::Off, &mut queue, &current, &mut history) {
            AfterEnd::Nothing => (),
            other => panic!("expected nothing left to play, got {other:?}"),
        }
    }

    /// An ending decides over the song that stopped: when `playing` holds another one -- a
    /// `/play` during an autoplay extract -- the ending stops instead of stopping it, and
    /// an empty entry means nothing plays yet, which the ending may decide over.
    #[test]
    fn an_ending_only_decides_over_its_own_song() {
        let stopped = "https://youtu.be/now";

        assert!(
            still_the_one(Some(stopped), stopped),
            "the song that stopped is still the one playing"
        );
        assert!(
            still_the_one(None, stopped),
            "nothing plays, so the ending decides over it"
        );
        assert!(
            !still_the_one(Some("https://youtu.be/other"), stopped),
            "a `/play` in the meantime is what plays now"
        );
    }

    /// A clip of a guess-the-song round is not a song that ends the queue: while a game runs
    /// in the server, an ending -- the clip running past a short song's end -- moves nothing.
    #[tokio::test]
    async fn a_game_keeps_the_clips_of_its_rounds_out_of_the_queue() {
        use crate::game::{Game, Games};
        use serenity::all::{ChannelId, UserId};
        use uuid::Uuid;

        let games: Games = Default::default();
        let guild = GuildId::new(7);

        assert!(!game_runs(&games, guild).await, "no game is running");

        games.write().await.insert(
            guild,
            Game {
                id: Uuid::new_v4(),
                channel: ChannelId::new(1),
                starter: UserId::new(2),
                scores: HashMap::new(),
                answer: None,
                guesses: tokio::sync::mpsc::channel(1).0,
                stop: crate::game::StopSignal::default(),
                skip: crate::game::SkipVotes::default(),
            },
        );

        assert!(
            game_runs(&games, guild).await,
            "a running game holds the server"
        );
    }

    /// Repeating a single song leaves the queue alone, so the row need not be written; every
    /// other ending moves the queue -- including the replay of a repeating queue over an
    /// empty one, which puts the finished song back in it -- so the row follows it.
    #[test]
    fn the_row_follows_the_queue_only_when_an_ending_moved_it() {
        let current = track("now");

        let mut queue = VecDeque::<YouTubeDl>::new();
        let mut history = VecDeque::new();
        let replay = after_end(RepeatMode::Song, &mut queue, &current, &mut history);
        assert!(
            !queue_changed(RepeatMode::Song, &replay),
            "a repeated song is not an ending, so nothing moved"
        );

        let mut queue = VecDeque::<YouTubeDl>::new();
        let mut history = VecDeque::new();
        let reappended = after_end(RepeatMode::Queue, &mut queue, &current, &mut history);
        assert!(
            queue_changed(RepeatMode::Queue, &reappended),
            "the finished song went back into the queue, so the queue moved"
        );

        let mut queue = VecDeque::from([track("next")]);
        let mut history = VecDeque::new();
        let advanced = after_end(RepeatMode::Off, &mut queue, &current, &mut history);
        assert!(
            queue_changed(RepeatMode::Off, &advanced),
            "the next song left the queue"
        );
    }
}
