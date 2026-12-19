// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]

//! Guess the song: `/guess [rounds] [playlist | genre | text]`, `/guess stop`,
//! `/guess genre add|remove|list` and `>gskip`.
//!
//! Each round plays one song from a random point in it and waits [`game::ROUND_SECS`]
//! seconds or the first right guess; a hint goes up at [`game::hint::HINT_SECS`] and
//! `>gskip` can end the round early with enough votes. The rounds run here, inside the
//! invocation, so the game's own state ([`game::Game`]) is what `/guess stop` and
//! `>gskip` and the message event reach: the running round is stopped or skipped by
//! notifying it, and the guesses arrive from [`crate::handlers`].
//!
//! The songs come from [`game::source::Source`]: a playlist link, a genre name this server
//! saved with `/guess genre add`, or search text that is auto-explored on YouTube.

use crate::{
    db,
    game::{
        self, Game, Games, Guess, SkipVotes, StopSignal, hint, matching, score,
        source::{self, Source},
    },
    models::{alias::Command, alias::Context, error::CommandError, stats},
    player::{self, PlayContext},
    shiba,
    utils::{
        guild::{GuildUtil, VoiceChannelState},
        join_voice_channel,
        seek::seek_to,
    },
    ytdl::{YouTubeDl, YouTubeDlError, sidecar, sidecar::SidecarError},
};
use rand::seq::SliceRandom;
use serenity::all::{GuildId, Permissions, UserId};
use songbird::{Call, tracks::PlayMode};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map::Entry};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc, mpsc::Receiver};
use tracing::warn;
use uuid::Uuid;

/// `/guess` with nothing to start with, in the server's own prefix.
fn usage(prefix: &str) -> String {
    format!(
        "Đoán bài hát: `{prefix}guess [số_lượt] [link playlist | thể loại | chữ tìm kiếm]` rồi `{prefix}guess stop`. `<:hutthuoc:779543902617206804>`"
    )
}

/// The source of a game the server did not choose one for: a search nobody configured.
const DEFAULT_SOURCE: &str = "vpop";

/// The longest a genre name or its source may be.
const MAX_GENRE_NAME: usize = 200;

/// The caller is not in a voice channel.
const NO_VOICE: &str =
    "Join vô voice channel đi rồi hãy kêu tao vào. <:hutthuoc:779543902617206804>";

/// A game already runs in this server.
const GAME_RUNNING: &str = "Đang có game đoán bài chạy rồi mà <:meow_glance:758735706360774666>";

/// The playlist holds nothing playable.
const EMPTY_PLAYLIST: &str =
    "Playlist đó không có bài nào để đoán <:pepe_suicide:758735705882361887>";

/// Every song of the playlist has been played.
const EXHAUSTED: &str =
    "Hết bài trong playlist rồi, tới bảng điểm thôi <:meow_woah:759037054968397904>";

/// The rounds argument is out of range.
const BAD_ROUNDS: &str =
    "Nhập vào đàng hoàng coi, số lượt chỉ từ 1 đến 30 <:meow_glance:758735706360774666>";

/// A game is not running.
const NO_GAME: &str = "Chưa có game đoán bài nào đang chạy đâu má <:voli:784077759001526272>";

/// Somebody other than the starter stopped the game.
const NOT_STARTER: &str =
    "Chỉ người bắt đầu game hoặc quản trị viên mới stop được <:meow_glance:758735706360774666>";

/// A round ran out without a right guess.
const TOO_SLOW: &str = "Hết 30 giây rồi, không ai đoán đúng <:pepe_suicide:758735705882361887>";

/// The players voted `>gskip` often enough for the answer to go up.
const SKIPPED: &str = "Đủ vote skip rồi, lên đáp án thôi <:pikachu_smile:767261524879867914>";

/// Somebody voted `>gskip` without being in the voice channel.
const NOT_PLAYER: &str =
    "Vô voice channel đi rồi mới vote skip được <:hutthuoc:779543902617206804>";

/// `/guess genre` with no subcommand, in the server's own prefix.
fn genre_usage(prefix: &str) -> String {
    format!(
        "Thể loại của server: `{prefix}guess genre add <tên> <link playlist hoặc chữ tìm kiếm>`, `{prefix}guess genre remove <tên>`, `{prefix}guess genre list`"
    )
}

/// A genre name that is not a name.
const BAD_GENRE: &str =
    "Nhập vào đàng hoàng coi, tên thể loại từ 1 đến 50 ký tự <:meow_glance:758735706360774666>";

/// Somebody other than an administrator saved or dropped a genre.
const NOT_ADMIN: &str =
    "Chỉ quản trị viên mới thêm hoặc xoá thể loại được <:meow_glance:758735706360774666>";

/// The server has no saved genre, in the server's own prefix.
fn no_genre(prefix: &str) -> String {
    format!(
        "Server chưa lưu thể loại nào. Thêm đi: `{prefix}guess genre add <tên> <link playlist hoặc chữ tìm kiếm>` <:pepe_suicide:758735705882361887>"
    )
}

/// Started a game of guess the song.
#[poise::command(
    slash_command,
    prefix_command,
    guild_only,
    subcommands("guess_start", "guess_stop", "guess_genre"),
    aliases("gts")
)]
pub async fn guess(
    ctx: Context<'_>,
    #[description = "Số lượt đoán rồi link playlist, thể loại hoặc chữ tìm kiếm"]
    #[rest]
    rest: Option<String>,
) -> Result<(), CommandError> {
    // `>gts` and `>guess` start the game with whatever was typed after them; `>guess`
    // alone only shows how to use it.
    match rest
        .as_deref()
        .map(str::trim)
        .filter(|rest| !rest.is_empty())
    {
        Some(rest) => {
            // `>gts 10 vpop` is the short way of `>guess start 10 vpop`: whatever was
            // typed after the command is split the same way.
            let (rounds, source) = split_rounds(rest);
            start(ctx, rounds, Some(source)).await
        }
        None => shiba::say(ctx, &usage(&ctx.data().config.shiba.prefix)).await,
    }
}

/// `typed` as `(rounds, source)`: a leading number is the rounds, the rest is the source.
fn split_rounds(typed: &str) -> (Option<u32>, String) {
    let mut words = typed.split_whitespace();

    match words.next().and_then(|word| word.parse::<u32>().ok()) {
        Some(rounds) => (Some(rounds), words.collect::<Vec<_>>().join(" ")),
        None => (None, typed.to_owned()),
    }
}

/// Play the songs of a playlist and let the players guess them.
///
/// The game joins the caller's voice channel and refuses to start while music is playing
/// or another game runs. The argument is a playlist link, a genre this server saved, or
/// search text; with nothing given the server's configured playlist is used, and when it
/// has none the game searches for [`DEFAULT_SOURCE`].
#[poise::command(slash_command, prefix_command, guild_only, rename = "start")]
pub async fn guess_start(
    ctx: Context<'_>,
    #[description = "Số lượt đoán, từ 1 đến 30 (mặc định 10)"]
    #[min = 1]
    #[max = 30]
    rounds: Option<u32>,
    #[description = "Link playlist YouTube, thể loại đã lưu, hoặc chữ tìm kiếm"]
    #[rest]
    rest: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    start(ctx, rounds, rest).await
}

/// The game itself: the checks, the source of the songs, then the rounds.
async fn start(
    ctx: Context<'_>,
    rounds: Option<u32>,
    rest: Option<String>,
) -> Result<(), CommandError> {
    let Ok(rounds) = game::parse_rounds(rounds) else {
        return shiba::say(ctx, BAD_ROUNDS).await;
    };

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let user_id = ctx.author().id;
    let bot_id = ctx.cache().current_user().id;
    let voice = ctx
        .guild()
        .ok_or(CommandError::GuildOnly)?
        .cmp_voice_channel(&bot_id, &user_id);

    let call = match voice {
        VoiceChannelState::None | VoiceChannelState::OnlyFirst(_) => {
            return shiba::say(ctx, NO_VOICE).await;
        }
        VoiceChannelState::Different(bot, _) => {
            return shiba::say(
                ctx,
                &format!("Tao đang ở <#{}> vô đó rồi hãy kêu má <:triggerred:780123687541145620>", bot.get()),
            )
            .await;
        }
        VoiceChannelState::OnlySecond(user_vc) => join_voice_channel(ctx, guild_id, user_vc).await?,
        VoiceChannelState::Same(_) => songbird::get(ctx.serenity_context())
            .await
            .unwrap()
            .get(guild_id)
            .ok_or(CommandError::InvalidOperation {
                cause: "no valid connection found, you may need to disconnect the bot manually and retry",
            })?,
    };

    // Clone the handle out and drop the guard before the `get_info` round-trip: `playing`
    // is one map shared by every guild, and a read lock held across it blocks the write
    // a starting track needs anywhere.
    let handle = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.track_handle.clone());

    let is_playing = match handle {
        Some(handle) => matches!(
            handle.get_info().await.map(|info| info.playing),
            Ok(PlayMode::Play | PlayMode::Pause)
        ),
        None => false,
    };

    if is_playing {
        return shiba::say(
            ctx,
            "Đang có bài phát rồi, stop đi rồi mới đoán bài chứ <:voli:784077759001526272>",
        )
        .await;
    }

    // The slot is taken here, checked and inserted under one guard, before anything is
    // awaited: the extract below takes seconds, and two invocations that both passed the
    // same check would otherwise run two games in the same server.
    let (sender, mut guesses) = mpsc::channel(game::GUESS_QUEUE);
    let game = Game {
        id: Uuid::new_v4(),
        channel: ctx.channel_id(),
        starter: user_id,
        scores: HashMap::new(),
        answer: None,
        guesses: sender,
        stop: StopSignal::default(),
        skip: SkipVotes::default(),
    };

    // The id of the game this invocation started, kept because the game itself goes into
    // the map: the slot is taken down by comparing it.
    let started = game.id;

    if !take_slot(&ctx.data().games, guild_id, game).await {
        return shiba::say(ctx, GAME_RUNNING).await;
    }

    let source = {
        let genres = saved_genres(ctx, guild_id).await;

        match rest
            .as_deref()
            .map(str::trim)
            .filter(|rest| !rest.is_empty())
        {
            Some(typed) => source::resolve_source(typed, &genres),
            None => match ctx.data().config.shiba.guess_playlist.as_deref() {
                Some(link) => Source::Playlist(link.to_owned()),
                None => Source::Search(DEFAULT_SOURCE.to_owned()),
            },
        }
    };

    // A listing takes seconds, so the reply is deferred before the extract.
    ctx.defer().await?;

    // A source that offers nothing playable leaves the slot this game took empty again, so
    // the next `>guess` is not answered with a game that is not there.
    let songs = match songs_of(&source).await {
        Ok(songs) => songs,
        Err(error) => {
            release_slot(&ctx.data().games, guild_id, started).await;
            return Err(CommandError::from(YouTubeDlError::from(error)));
        }
    };

    if songs.is_empty() {
        release_slot(&ctx.data().games, guild_id, started).await;
        return shiba::say(ctx, EMPTY_PLAYLIST).await;
    }

    let played = play_rounds(ctx, call, songs, rounds, &mut guesses).await;

    // Only this game's slot goes: one started while this was running stays.
    release_slot(&ctx.data().games, guild_id, started).await;
    played
}

/// Take this server's game slot: the game goes in when no game is running yet.
///
/// The check and the insert are one guard, so no await sits between them and two
/// invocations cannot both take the slot.
async fn take_slot(games: &Games, guild_id: GuildId, game: Game) -> bool {
    let mut games = games.write().await;

    match games.entry(guild_id) {
        Entry::Occupied(_) => false,
        Entry::Vacant(slot) => {
            slot.insert(game);
            true
        }
    }
}

/// Take down the game this invocation started, and only it: a game started while it was
/// running keeps its slot. Whether one went is reported, so a game that never took a slot
/// takes nobody's.
async fn release_slot(games: &Games, guild_id: GuildId, started: Uuid) -> bool {
    let mut games = games.write().await;

    if games
        .get(&guild_id)
        .is_some_and(|running| running.id == started)
    {
        games.remove(&guild_id);
        return true;
    }

    false
}

/// End the running game with the final scores.
///
/// Only the starter or an administrator may stop it; a running round is stopped at once.
#[poise::command(slash_command, prefix_command, guild_only, rename = "stop")]
pub async fn guess_stop(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    stop_running(ctx).await
}

/// The stop itself: only the starter, an administrator or the owner may ask for it.
async fn stop_running(ctx: Context<'_>) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let user_id = ctx.author().id;

    let running = {
        let games = ctx.data().games.read().await;
        games
            .get(&guild_id)
            .map(|game| (game.starter, game.stop.clone()))
    };

    let Some((starter, stop)) = running else {
        return shiba::say(ctx, NO_GAME).await;
    };

    if user_id != starter && !is_admin(&ctx).await && !ctx.data().config.is_owner(&user_id) {
        return shiba::say(ctx, NOT_STARTER).await;
    }

    stop.request();

    tracing::info!("the running game was stopped");
    Ok(())
}

/// `>stopguess`: the same stop, under the name the plan gives it.
#[poise::command(prefix_command, guild_only)]
pub async fn stopguess(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    stop_running(ctx).await
}

/// Vote to end the round in progress, with half of the players.
#[poise::command(slash_command, prefix_command, guild_only)]
pub async fn gskip(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Cloned out of the game, so no guard is held while the vote is counted or posted.
    let skip = {
        let games = ctx.data().games.read().await;
        games.get(&guild_id).map(|game| game.skip.clone())
    };

    let Some(skip) = skip else {
        return shiba::say(ctx, NO_GAME).await;
    };

    let players = players_in_voice(&ctx);
    if !players.contains(&ctx.author().id) {
        return shiba::say(ctx, NOT_PLAYER).await;
    }

    let votes = skip.add(ctx.author().id).await;
    let needed = score::skip_votes_needed(players.len());

    shiba::say(
        ctx,
        &format!("Đã vote skip bài này, số vote hiện tại: **{votes}/{needed}**"),
    )
    .await
}

/// The genres this server saved, so a name typed to `/guess start` resolves.
#[poise::command(
    slash_command,
    prefix_command,
    guild_only,
    subcommands("genre_add", "genre_remove", "genre_list"),
    rename = "genre"
)]
pub async fn guess_genre(ctx: Context<'_>) -> Result<(), CommandError> {
    shiba::say(ctx, &genre_usage(&ctx.data().config.shiba.prefix)).await
}

/// Save what a genre name resolves to, for this server.
#[poise::command(slash_command, prefix_command, guild_only, rename = "add")]
pub async fn genre_add(
    ctx: Context<'_>,
    #[description = "Tên thể loại"] name: String,
    #[description = "Link playlist YouTube hoặc chữ tìm kiếm"]
    #[rest]
    source: String,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    if !is_admin(&ctx).await {
        return shiba::say(ctx, NOT_ADMIN).await;
    }

    let name = name.trim().to_owned();
    let source = source.trim().to_owned();

    if name.is_empty()
        || name.chars().count() > MAX_GENRE_NAME
        || source.is_empty()
        || source.chars().count() > MAX_GENRE_NAME
    {
        return shiba::say(ctx, BAD_GENRE).await;
    }

    if let Err(error) = db::add_genre(&ctx.data().db, guild_id, &name, &source).await {
        warn!(error = ?error, "a genre was not saved");
        return shiba::say(
            ctx,
            &format!("Không lưu được thể loại **{name}** <:pepe_suicide:758735705882361887>"),
        )
        .await;
    }

    shiba::say(
        ctx,
        &format!("Đã lưu thể loại **{name}** <:hutthuoc:779543902617206804>"),
    )
    .await
}

/// Drop one of this server's genres.
#[poise::command(slash_command, prefix_command, guild_only, rename = "remove")]
pub async fn genre_remove(
    ctx: Context<'_>,
    #[description = "Tên thể loại"] name: String,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    if !is_admin(&ctx).await {
        return shiba::say(ctx, NOT_ADMIN).await;
    }

    let removed = match db::remove_genre(&ctx.data().db, guild_id, name.trim()).await {
        Ok(removed) => removed,
        Err(error) => {
            warn!(error = ?error, "a genre was not removed");
            false
        }
    };

    if !removed {
        return shiba::say(
            ctx,
            &format!("Chưa lưu thể loại **{name}** đâu má <:pepe_suicide:758735705882361887>"),
        )
        .await;
    }

    shiba::say(
        ctx,
        &format!("Đã xoá thể loại **{name}** <:hutthuoc:779543902617206804>"),
    )
    .await
}

/// List this server's genres.
#[poise::command(slash_command, prefix_command, guild_only, rename = "list")]
pub async fn genre_list(ctx: Context<'_>) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    let genres = saved_genres(ctx, guild_id).await;
    if genres.is_empty() {
        return shiba::say(ctx, &no_genre(&ctx.data().config.shiba.prefix)).await;
    }

    let lines = genres
        .iter()
        .map(|(name, source)| format!("• **{name}** — {source}"))
        .collect::<Vec<_>>()
        .join("\n");

    shiba::say(ctx, &format!("Thể loại của server:\n{lines}")).await
}

/// What came out of a round: who guessed it, and what the players did along the way.
struct RoundResult {
    /// The right guess, when somebody got it inside the time.
    winner: Option<Guess>,
    /// Whether the winning guess itself named the artist, which is worth one more point for
    /// the player who typed it.
    artist_named: bool,
    /// Whether the players voted `>gskip` often enough for the answer to go up.
    skipped: bool,
}

/// Run every round: a random unplayed song, a clip in it, [`game::ROUND_SECS`] for the
/// players, then the answer and the scores.
async fn play_rounds(
    ctx: Context<'_>,
    call: Arc<Mutex<Call>>,
    songs: Vec<game::Song>,
    rounds: u32,
    guesses: &mut Receiver<Guess>,
) -> Result<(), CommandError> {
    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    // The songs of a round are clips the players guess at, not songs they listen to, so
    // they are not remembered as plays.
    let mut play = PlayContext::try_from(ctx)?;
    play.listening = false;
    let mut played = HashSet::new();

    // Cloned out of the game so no guard is held while a round is played and posted.
    let stop = stop_of(ctx, guild_id).await;

    for round in 1..=rounds {
        // The generator is not `Send`, so it lives and dies inside this block, never
        // across an await.
        let chosen = {
            let mut rng = rand::rng();
            game::next_song(&songs, &played, &mut rng)
        };

        let Some(song) = chosen else {
            shiba::say(ctx, EXHAUSTED).await?;
            break;
        };
        played.insert(song.url.clone());

        let skip = skip_of(ctx, guild_id).await.unwrap_or_default();
        skip.clear().await;
        let players = players_in_voice(&ctx).len();

        let track = YouTubeDl::new(song.url.clone()).requested_by(ctx.author().id);
        let meta = match player::play_track(play.clone(), call.clone(), track).await {
            Ok(meta) => meta,
            Err(error) => {
                warn!(error = ?error, url = song.url, "a round's song did not start");
                continue;
            }
        };

        let title = meta.title.clone().unwrap_or_default();
        let artist = artist_of(&meta);

        // The answer is up before the clip is sought, so a guess typed while the song
        // starts is read against it. The guard is dropped before the seek round-trip.
        set_answer(ctx, guild_id, title.clone(), artist.clone()).await;

        let start = {
            let mut rng = rand::rng();
            matching::clip_start(meta.duration.unwrap_or_default(), &mut rng)
        };
        // The same move `/seek` makes, so a server with effects on gets its clip started
        // at the point the round chose instead of a seek the raw PCM cannot take.
        let current = ctx
            .data()
            .playing
            .read()
            .await
            .get(&guild_id)
            .map(|playing| (playing.ytdlfile.clone(), playing.track_handle.clone()));

        if let Some((ytdlfile, handle)) = current
            && let Err(error) = seek_to(ctx, &ytdlfile, &handle, start).await
        {
            warn!(error = ?error, "the round could not be seeked");
        }

        shiba::say(
            ctx,
            &format!(
                "🎧 Lượt **{round}/{total}** — đoán tên bài hát đi má, gõ đáp án vào đây!",
                round = round,
                total = rounds
            ),
        )
        .await?;

        // The clock of the round starts with the question, so the points are the speed of
        // the guess and not of the game.
        let started = tokio::time::Instant::now();

        let result = wait_for_guess(ctx, guesses, &title, artist.as_deref(), &skip, players).await;
        // The clip ends with the round: it must not play on through the reveal, or run
        // to its end after the game and wake autoplay.
        end_clip(ctx, guild_id).await;

        match result.winner {
            Some(winner) => {
                let points = score::award(started.elapsed().as_secs_f64(), result.artist_named);
                score(ctx, guild_id, winner.user, points).await;

                shiba::say(
                    ctx,
                    &format!(
                        "Đúng rồi! {} +{points} điểm <:pikachu_smile:767261524879867914>",
                        shiba::display_name(ctx, winner.user)
                    ),
                )
                .await?;
            }
            None => {
                shiba::say(ctx, if result.skipped { SKIPPED } else { TOO_SLOW }).await?;
            }
        }

        let artist_line = match &artist {
            Some(artist) => format!(" ({artist})"),
            None => String::new(),
        };
        shiba::say(
            ctx,
            &format!(
                "Đáp án là: **{title}**{artist}",
                title = title,
                artist = artist_line
            ),
        )
        .await?;

        shiba::say(
            ctx,
            &format!("📊 Bảng điểm:\n{}", scores_of(ctx, guild_id).await),
        )
        .await?;

        // A stop asked for during the round ends the game here, with the final scores.
        if stop.is_stopped() {
            break;
        }
    }

    shiba::say(
        ctx,
        &format!(
            "🏁 Kết thúc rồi! Bảng điểm cuối cùng:\n{}",
            scores_of(ctx, guild_id).await
        ),
    )
    .await?;

    Ok(())
}

/// Wait for the first right guess of a round, or for [`game::ROUND_SECS`], or for
/// [`game::hint::HINT_SECS`] (which posts the hint and carries on), or for `>gskip` with
/// enough votes, or for `/guess stop`.
async fn wait_for_guess(
    ctx: Context<'_>,
    guesses: &mut Receiver<Guess>,
    title: &str,
    artist: Option<&str>,
    skip: &SkipVotes,
    players: usize,
) -> RoundResult {
    let guild_id = ctx.guild_id().unwrap_or_default();
    let needed = score::skip_votes_needed(players);
    let mut hint_sent = false;

    let hint_at = tokio::time::sleep(Duration::from_secs(hint::HINT_SECS));
    tokio::pin!(hint_at);

    let limit = tokio::time::sleep(Duration::from_secs(game::ROUND_SECS));
    tokio::pin!(limit);

    let stop = stop_of(ctx, guild_id).await;

    loop {
        // Checked before waiting, so a vote cast between two rounds is not lost.
        if skip.count().await >= needed {
            return RoundResult {
                winner: None,
                artist_named: false,
                skipped: true,
            };
        }

        let timed_out = RoundResult {
            winner: None,
            artist_named: false,
            skipped: false,
        };

        tokio::select! {
            _ = &mut limit => return timed_out,

            // Stopping ends the round that is running.
            _ = stop.wait() => return timed_out,

            // A vote wakes the round, which counts them at the top of this loop.
            _ = skip.wait() => {}

            // The hint goes up once, halfway through the round.
            _ = &mut hint_at, if !hint_sent => {
                hint_sent = true;
                let _ = shiba::say(
                    ctx,
                    &format!("Gợi ý cho má: `{}` <:hutthuoc:779543902617206804>", hint::hint(title)),
                )
                .await;
            }

            guess = guesses.recv() => match guess {
                Some(guess) => {
                    // The extra point is worth for the guess that named the artist and got
                    // it right, so it travels with that guess and not with the round.
                    let named = score::names_artist(&guess.text, artist);

                    if matching::is_correct(&guess.text, title, artist) {
                        return RoundResult {
                            winner: Some(guess),
                            artist_named: named,
                            skipped: false,
                        };
                    }
                }
                // The game ended, so the sender with it.
                None => return timed_out,
            },
        }
    }
}

/// The songs a source offers: a playlist as it lists them, or a search that is
/// auto-explored and shuffled, with the results a round cannot use dropped.
async fn songs_of(source: &Source) -> Result<Vec<game::Song>, SidecarError> {
    match source {
        Source::Playlist(link) => {
            let listing = sidecar::extract_flat_first(link, game::PLAYLIST_ENTRIES).await?;
            Ok(game::songs(&listing))
        }
        Source::Search(text) => {
            let listing =
                sidecar::extract_flat_first(&source::search_query(text), source::SEARCH_ENTRIES)
                    .await?;

            let mut songs: Vec<game::Song> = game::songs(&listing)
                .into_iter()
                .filter(|song| source::guessable(song.duration))
                .collect();

            // A search comes back by relevance, so a game would always open with the same
            // song.
            let mut rng = rand::rng();
            songs.shuffle(&mut rng);

            Ok(songs)
        }
    }
}

/// The genres this server saved. A database that cannot be read leaves a game without
/// genres rather than without a game.
async fn saved_genres(ctx: Context<'_>, guild_id: GuildId) -> BTreeMap<String, String> {
    match db::genres(&ctx.data().db, guild_id).await {
        Ok(genres) => genres,
        Err(error) => {
            warn!(error = ?error, "the saved genres could not be read");
            BTreeMap::new()
        }
    }
}

/// The players of a round: the members of the voice channel the bot is in, bots left out.
fn players_in_voice(ctx: &Context<'_>) -> Vec<UserId> {
    let Some(guild) = ctx.guild() else {
        return Vec::new();
    };

    let bot = ctx.cache().current_user().id;
    let Some(channel) = guild.get_user_voice_channel(&bot) else {
        return Vec::new();
    };

    guild
        .voice_states
        .iter()
        .filter(|(user, state)| {
            state.channel_id == Some(channel)
                && **user != bot
                && guild
                    .members
                    .get(user)
                    .is_none_or(|member| !member.user.bot)
        })
        .map(|(user, _)| *user)
        .collect()
}

/// Whether the caller administers the server.
async fn is_admin(ctx: &Context<'_>) -> bool {
    ctx.author_member()
        .await
        .and_then(|member| member.permissions)
        .is_some_and(Permissions::administrator)
}

/// The stop signal of the running game, cloned out of it.
async fn stop_of(ctx: Context<'_>, guild_id: GuildId) -> StopSignal {
    ctx.data()
        .games
        .read()
        .await
        .get(&guild_id)
        .map(|game| game.stop.clone())
        .unwrap_or_default()
}

/// The `>gskip` votes of the running game, cloned out of it.
async fn skip_of(ctx: Context<'_>, guild_id: GuildId) -> Option<SkipVotes> {
    ctx.data()
        .games
        .read()
        .await
        .get(&guild_id)
        .map(|game| game.skip.clone())
}

/// Add `points` to a player, on the running game and in the database, where `/profile` and
/// `/leaderboard` read them.
async fn score(ctx: Context<'_>, guild_id: GuildId, user: UserId, points: u32) {
    // The game guard is dropped before the database is written: the map is shared by every
    // server, and a guard held across an await blocks every writer of that shard.
    let mut games = ctx.data().games.write().await;
    if let Some(game) = games.get_mut(&guild_id) {
        *game.scores.entry(user).or_default() += points;
    }
    drop(games);

    // The points of a won round are kept, so the leaderboard outlives the game.
    if let Err(error) = stats::add_points(&ctx.data().db, guild_id, user, points).await {
        warn!(error = ?error, "guess points were not stored");
    }
}

/// Record the song of the round in progress, so a guess is read against it.
async fn set_answer(ctx: Context<'_>, guild_id: GuildId, title: String, artist: Option<String>) {
    let mut games = ctx.data().games.write().await;
    if let Some(game) = games.get_mut(&guild_id) {
        game.answer = Some((title, artist));
    }
}

/// The scoreboard of the running game, most points first.
async fn scores_of(ctx: Context<'_>, guild_id: GuildId) -> String {
    let entries: Vec<(String, u32)> = {
        let games = ctx.data().games.read().await;
        let Some(game) = games.get(&guild_id) else {
            return game::scoreboard(&[]);
        };

        game.scores
            .iter()
            .map(|(user, points)| (shiba::display_name(ctx, *user), *points))
            .collect()
    };

    let pairs: Vec<(&str, u32)> = entries
        .iter()
        .map(|(name, points)| (name.as_str(), *points))
        .collect();

    game::scoreboard(&pairs)
}

/// The artist a song is guessed against: yt-dlp's artist when the upload has one.
///
/// The channel and the uploader are not an artist -- they are the channel that uploaded the
/// song -- so they are not a name a player can guess or be paid for naming. With none, the
/// round is guessed by its title alone.
fn artist_of(meta: &crate::ytdl::YouTubeDlMetadata) -> Option<String> {
    meta.artist
        .as_deref()
        .map(str::trim)
        .filter(|artist| !artist.is_empty())
        .map(str::to_owned)
}

/// The `/guess` command, with a description for the slash registration.
pub fn command() -> Command {
    let mut command = guess();
    command.description = Some("Đoán bài hát từ playlist của server".to_owned());

    for subcommand in command.subcommands.iter_mut() {
        subcommand.description = Some(match subcommand.name.as_str() {
            "start" => "Bắt đầu một game đoán bài".to_owned(),
            "stop" => "Kết thúc game đoán bài đang chạy".to_owned(),
            "genre" => "Thể loại của server để đoán bài".to_owned(),
            _ => subcommand.description.take().unwrap_or_default(),
        });

        for genre in subcommand.subcommands.iter_mut() {
            genre.description = Some(match genre.name.as_str() {
                "add" => "Lưu một thể loại: link playlist hoặc chữ tìm kiếm".to_owned(),
                "remove" => "Xoá một thể loại của server".to_owned(),
                "list" => "Xem các thể loại của server".to_owned(),
                _ => genre.description.take().unwrap_or_default(),
            });
        }
    }

    command
}

/// Stop the round's clip the way `/stop` does: the playing entry is taken out (guard
/// released in the same statement) and its track stopped. A stopped track never
/// advances the queue, so nothing plays after it.
async fn end_clip(ctx: Context<'_>, guild_id: serenity::all::GuildId) {
    let removed = ctx.data().playing.write().await.remove(&guild_id);
    if let Some(playing) = removed
        && let Err(error) = playing.track_handle.stop()
    {
        warn!(error = ?error, "the round's clip did not stop");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serenity::all::ChannelId;

    fn metadata(
        artist: Option<&str>,
        uploader: Option<&str>,
        channel: Option<&str>,
    ) -> crate::ytdl::YouTubeDlMetadata {
        crate::ytdl::YouTubeDlMetadata {
            artist: artist.map(str::to_owned),
            album: None,
            channel: channel.map(str::to_owned),
            duration: None,
            filesize: None,
            http_headers: None,
            release_date: None,
            thumbnail: None,
            title: None,
            track: None,
            upload_date: None,
            uploader: uploader.map(str::to_owned),
            url: String::new(),
            webpage_url: None,
            protocol: None,
            timestamp: None,
            uploader_url: None,
            channel_url: None,
            is_live: None,
            available_at: None,
        }
    }

    /// Only an upload that carries an artist is guessed against one: the channel that
    /// uploaded the song is not its artist, and a name from it would be neither a match nor
    /// a point worth naming.
    #[test]
    fn only_the_artist_of_the_upload_is_guessed_against() {
        assert_eq!(
            artist_of(&metadata(Some("Sơn Tùng M-TP"), None, None)).as_deref(),
            Some("Sơn Tùng M-TP")
        );
        assert_eq!(
            artist_of(&metadata(None, Some("HOSE"), Some("HOSE"))),
            None,
            "the uploader is not the artist"
        );
        assert_eq!(
            artist_of(&metadata(Some("  "), Some("HOSE"), None)),
            None,
            "an empty artist is no artist"
        );
        assert_eq!(artist_of(&metadata(None, None, None)), None);
    }

    /// The extra point for naming the artist travels with the guess that named it: two
    /// players, one typing the title and one naming the artist, are paid for what each of
    /// them typed and not for the round.
    #[test]
    fn the_artist_point_goes_with_the_guess_that_named_it() {
        let titled = "ta cloud Sơn Tùng M-TP";
        assert!(
            matching::is_correct(titled, "Ta Cloud", Some("Sơn Tùng M-TP")),
            "a guess with the title in it is right"
        );
        assert!(
            score::names_artist(titled, Some("Sơn Tùng M-TP")),
            "and it names the artist, so it is worth the extra point"
        );

        let title_only = "ta cloud";
        assert!(
            matching::is_correct(title_only, "Ta Cloud", Some("Sơn Tùng M-TP")),
            "the title alone is right"
        );
        assert!(
            !score::names_artist(title_only, Some("Sơn Tùng M-TP")),
            "but nobody who typed only the title named the artist"
        );

        let artist_only = "Sơn Tùng M-TP";
        assert!(
            matching::is_correct(artist_only, "Ta Cloud", Some("Sơn Tùng M-TP")),
            "the artist of the song is a way of naming it"
        );
        assert!(
            score::names_artist(artist_only, Some("Sơn Tùng M-TP")),
            "and it named the artist, so that player gets the extra point"
        );
    }

    /// One game per server: the second invocation is answered while the first runs, and a
    /// game that did not take the slot takes nobody's down -- nor a game that started after
    /// it.
    #[tokio::test]
    async fn one_game_holds_the_slot_and_each_game_releases_its_own() {
        let games: Games = Default::default();
        let guild = GuildId::new(7);

        let game = Game {
            id: Uuid::new_v4(),
            channel: ChannelId::new(1),
            starter: UserId::new(2),
            scores: HashMap::new(),
            answer: None,
            guesses: mpsc::channel(4).0,
            stop: StopSignal::default(),
            skip: SkipVotes::default(),
        };
        let started = game.id;

        assert!(
            take_slot(&games, guild, game).await,
            "the first game takes the slot"
        );

        let second = Game {
            id: Uuid::new_v4(),
            channel: ChannelId::new(1),
            starter: UserId::new(3),
            scores: HashMap::new(),
            answer: None,
            guesses: mpsc::channel(4).0,
            stop: StopSignal::default(),
            skip: SkipVotes::default(),
        };
        assert!(
            !take_slot(&games, guild, second).await,
            "a second game is refused"
        );
        assert!(
            games.read().await.contains_key(&guild),
            "the first one still runs"
        );

        assert!(
            !release_slot(&games, guild, Uuid::new_v4()).await,
            "a game that never took the slot takes nobody's down"
        );
        assert!(
            release_slot(&games, guild, started).await,
            "the game that started releases its own slot"
        );
        assert!(!games.read().await.contains_key(&guild));
    }

    /// The replies name the game in the prefix the server set, so `>guess` under a `!`
    /// prefix does not send people to a command that is not there.
    #[test]
    fn the_replies_name_the_game_in_the_configured_prefix() {
        for (reply, command) in [
            (usage("!"), "!guess stop"),
            (genre_usage("!"), "!guess genre list"),
            (no_genre("!"), "!guess genre add"),
        ] {
            assert!(reply.contains(command), "{reply} does not name `{command}`");
            assert!(
                !reply.contains(">guess"),
                "{reply} keeps the prefix Shiba is called with"
            );
        }
    }

    /// `>gts 10 vpop` and `>guess 10 vpop` are the short way of `>guess start 10 vpop`.
    #[test]
    fn a_typed_command_splits_rounds_from_its_source() {
        assert_eq!(split_rounds("10 vpop"), (Some(10), "vpop".to_owned()));
        assert_eq!(split_rounds("10"), (Some(10), String::new()));
        assert_eq!(
            split_rounds("vpop"),
            (None, "vpop".to_owned()),
            "no number means the default rounds"
        );
        assert_eq!(
            split_rounds("nhac 5 tre"),
            (None, "nhac 5 tre".to_owned()),
            "a number that is not first is part of the source"
        );
    }

    /// The names of the game and of its subcommands are what the slash registration and
    /// the prefix parser dispatch on, so the descriptions must land on the renamed ones.
    #[test]
    fn the_command_and_its_subcommands_are_described() {
        let command = command();

        assert_eq!(command.name, "guess");
        assert_eq!(command.aliases, vec!["gts".to_owned()]);

        let subcommands: Vec<&str> = command
            .subcommands
            .iter()
            .map(|sub| {
                assert!(
                    sub.description
                        .as_deref()
                        .is_some_and(|desc| !desc.is_empty()),
                    "`{}` has no description",
                    sub.name
                );
                sub.name.as_str()
            })
            .collect();
        assert_eq!(subcommands, vec!["start", "stop", "genre"]);

        let genre = command
            .subcommands
            .iter()
            .find(|sub| sub.name == "genre")
            .expect("the genre subcommand");
        let names: Vec<&str> = genre
            .subcommands
            .iter()
            .map(|sub| {
                assert!(
                    sub.description
                        .as_deref()
                        .is_some_and(|desc| !desc.is_empty()),
                    "`{}` has no description",
                    sub.name
                );
                sub.name.as_str()
            })
            .collect();
        assert_eq!(names, vec!["add", "remove", "list"]);
    }
}
