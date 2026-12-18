// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]

//! Guess the song: `/guess start [rounds] [playlist]`, `/guess stop`.
//!
//! Each round plays one song of the server's playlist from a random point in it and waits
//! [`game::ROUND_SECS`] seconds or the first right guess. The rounds run here, inside the
//! invocation, so the game's own state ([`game::Game`]) is what `/guess stop` and the
//! message event reach: the running round is stopped by notifying it, and the guesses
//! arrive from [`crate::handlers`].

use crate::{
    game::{self, Game, Guess, StopSignal, matching},
    models::{alias::Command, alias::Context, error::CommandError},
    player::{self, PlayContext},
    shiba,
    utils::{
        guild::{GuildUtil, VoiceChannelState},
        join_voice_channel,
    },
    ytdl::{YouTubeDl, YouTubeDlError, sidecar},
};
use serenity::all::{GuildId, Permissions, UserId};
use songbird::{Call, tracks::PlayMode};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc, mpsc::Receiver};
use tracing::warn;

/// `>guess` with no subcommand.
const USAGE: &str = "Đoán bài hát: `>guess start [số_lượt] [link playlist]` rồi `>guess stop`. `<:hutthuoc:779543902617206804>`";

/// The caller is not in a voice channel.
const NO_VOICE: &str =
    "Join vô voice channel đi rồi hãy kêu tao vào. <:hutthuoc:779543902617206804>";

/// A game already runs in this server.
const GAME_RUNNING: &str = "Đang có game đoán bài chạy rồi mà <:meow_glance:758735706360774666>";

/// No playlist was given and the server has none configured.
const NO_PLAYLIST: &str = "Chưa có playlist nào để đoán bài. Chỉ vô link playlist hoặc đặt `guess_playlist` trong config đi <:hutthuoc:779543902617206804>";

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

/// Started a game of guess the song.
#[poise::command(
    slash_command,
    prefix_command,
    guild_only,
    subcommands("guess_start", "guess_stop")
)]
pub async fn guess(ctx: Context<'_>) -> Result<(), CommandError> {
    shiba::say(ctx, USAGE).await
}

/// Play the songs of a playlist and let the players guess them.
///
/// The game joins the caller's voice channel and refuses to start while music is playing
/// or another game runs. Each round plays one song from a random point in it for
/// [`game::ROUND_SECS`] seconds or until somebody guesses it right.
#[poise::command(slash_command, prefix_command, guild_only)]
pub async fn guess_start(
    ctx: Context<'_>,
    #[description = "Số lượt đoán, từ 1 đến 30 (mặc định 10)"]
    #[min = 1]
    #[max = 30]
    rounds: Option<u32>,
    #[description = "Link playlist YouTube"]
    #[rest]
    playlist: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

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
    if ctx.data().games.read().await.contains_key(&guild_id) {
        return shiba::say(ctx, GAME_RUNNING).await;
    }

    let playlist = playlist
        .map(|playlist| playlist.trim().to_owned())
        .filter(|playlist| !playlist.is_empty())
        .or_else(|| ctx.data().config.shiba.guess_playlist.clone());

    let Some(playlist) = playlist else {
        return shiba::say(ctx, NO_PLAYLIST).await;
    };

    // A playlist listing takes seconds, so the reply is deferred before the extract.
    ctx.defer().await?;
    let listing = sidecar::extract_flat_first(&playlist, game::PLAYLIST_ENTRIES)
        .await
        .map_err(YouTubeDlError::from)?;
    let songs = game::songs(&listing);
    if songs.is_empty() {
        return shiba::say(ctx, EMPTY_PLAYLIST).await;
    }

    let (sender, mut guesses) = mpsc::channel(game::GUESS_QUEUE);
    let game_state = Game {
        channel: ctx.channel_id(),
        starter: user_id,
        scores: HashMap::new(),
        answer: None,
        guesses: sender,
        stop: StopSignal::default(),
    };

    ctx.data().games.write().await.insert(guild_id, game_state);

    let played = play_rounds(ctx, call, songs, rounds, &mut guesses).await;

    ctx.data().games.write().await.remove(&guild_id);
    played
}

/// End the running game with the final scores.
///
/// Only the starter or an administrator may stop it; a running round is stopped at once.
#[poise::command(slash_command, prefix_command, guild_only)]
pub async fn guess_stop(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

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

    let is_admin = ctx
        .author_member()
        .await
        .and_then(|member| member.permissions)
        .map(Permissions::administrator)
        .unwrap_or(false);

    if user_id != starter && !is_admin && !ctx.data().config.is_owner(&user_id) {
        return shiba::say(ctx, NOT_STARTER).await;
    }

    stop.request();

    tracing::info!("the running game was stopped");
    Ok(())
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
    let play = PlayContext::try_from(ctx)?;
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
        let handle = ctx
            .data()
            .playing
            .read()
            .await
            .get(&guild_id)
            .map(|playing| playing.track_handle.clone());

        if let Some(handle) = handle
            && let Err(error) = handle.seek_async(Duration::from_secs_f64(start)).await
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

        let winner = wait_for_guess(ctx, guesses, &title, artist.as_deref()).await;
        // The clip ends with the round: it must not play on through the reveal, or run
        // to its end after the game and wake autoplay.
        end_clip(ctx, guild_id).await;

        if let Some(winner) = &winner {
            score(ctx, guild_id, winner.user, 1).await;
            shiba::say(
                ctx,
                &format!(
                    "Đúng rồi! {} +1 điểm <:pikachu_smile:767261524879867914>",
                    name_of(ctx, winner.user)
                ),
            )
            .await?;
        } else {
            shiba::say(ctx, TOO_SLOW).await?;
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
/// `/guess stop`.
async fn wait_for_guess(
    ctx: Context<'_>,
    guesses: &mut Receiver<Guess>,
    title: &str,
    artist: Option<&str>,
) -> Option<Guess> {
    let guild_id = ctx.guild_id()?;

    let stop = stop_of(ctx, guild_id).await;

    let limit = tokio::time::sleep(Duration::from_secs(game::ROUND_SECS));
    tokio::pin!(limit);

    loop {
        tokio::select! {
            _ = &mut limit => return None,

            // Stopping ends the round that is running.
            _ = stop.wait() => return None,

            guess = guesses.recv() => match guess {
                Some(guess) => {
                    if matching::is_correct(&guess.text, title, artist) {
                        return Some(guess);
                    }
                }
                // The game ended, so the sender with it.
                None => return None,
            },
        }
    }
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

/// Add `points` to a player, on the running game.
async fn score(ctx: Context<'_>, guild_id: GuildId, user: UserId, points: u32) {
    let mut games = ctx.data().games.write().await;
    if let Some(game) = games.get_mut(&guild_id) {
        *game.scores.entry(user).or_default() += points;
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
            .map(|(user, points)| (name_of(ctx, *user), *points))
            .collect()
    };

    let pairs: Vec<(&str, u32)> = entries
        .iter()
        .map(|(name, points)| (name.as_str(), *points))
        .collect();

    game::scoreboard(&pairs)
}

/// How a player is shown on the scoreboard: their display name where they are in the
/// server, their Discord name otherwise.
fn name_of(ctx: Context<'_>, user: UserId) -> String {
    let from_server = ctx.guild().and_then(|guild| {
        guild
            .members
            .get(&user)
            .map(|member| member.display_name().to_owned())
    });

    if let Some(name) = from_server {
        return name;
    }

    ctx.cache()
        .user(user)
        .map(|user| user.name.clone())
        .unwrap_or_else(|| user.get().to_string())
}

/// The artist a song is guessed against: yt-dlp's artist when the upload has one, the
/// channel otherwise.
fn artist_of(meta: &crate::ytdl::YouTubeDlMetadata) -> Option<String> {
    [
        meta.artist.as_deref(),
        meta.uploader.as_deref(),
        meta.channel.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|artist| !artist.is_empty())
    .map(str::to_owned)
}

/// The `/guess` command, with a description for the slash registration.
pub fn command() -> Command {
    let mut command = guess();
    command.description = Some("Đoán bài hát từ playlist của server".to_owned());

    for subcommand in command.subcommands.iter_mut() {
        subcommand.description = Some(match subcommand.name.as_str() {
            "guess_start" => "Bắt đầu một game đoán bài".to_owned(),
            "guess_stop" => "Kết thúc game đoán bài đang chạy".to_owned(),
            _ => subcommand.description.take().unwrap_or_default(),
        });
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

    #[test]
    fn the_artist_falls_back_to_the_channel() {
        let metadata = |artist: Option<&str>, uploader: Option<&str>, channel: Option<&str>| {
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
        };

        assert_eq!(
            artist_of(&metadata(Some("Sơn Tùng M-TP"), None, None)).as_deref(),
            Some("Sơn Tùng M-TP")
        );
        assert_eq!(
            artist_of(&metadata(None, Some("HOSE"), Some("HOSE"))).as_deref(),
            Some("HOSE")
        );
        assert_eq!(
            artist_of(&metadata(None, Some("  "), Some("V-Pop"))).as_deref(),
            Some("V-Pop")
        );
        assert_eq!(artist_of(&metadata(None, None, None)), None);
    }
}
