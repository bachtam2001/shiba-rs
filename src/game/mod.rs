//! Guess the song.
//!
//! One game runs per server: [`Game`] holds where the guesses are read from, who started
//! it, what the players scored and, while a round runs, the answer they are chasing. The
//! running rounds live in [`crate::commands::guess`]; this module holds the state, the
//! playlist reading and the pure rules, so [`crate::handlers`] can feed a message to a
//! game and the choice of a song can be tested without the sidecar.

pub mod hint;
pub mod matching;
pub mod score;
pub mod source;

use rand::Rng;
use rand::seq::IndexedRandom;
use serenity::all::{ChannelId, GuildId, Message, UserId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::{Mutex, Notify, RwLock, mpsc};
use uuid::Uuid;

/// How long a round lasts before the answer is shown.
pub const ROUND_SECS: u64 = 30;

/// How many rounds a game runs: the argument is clamped into this range.
pub const ROUNDS_MIN: u32 = 1;
pub const ROUNDS_MAX: u32 = 30;
pub const ROUNDS_DEFAULT: u32 = 10;

/// How much of a playlist is listed. A YouTube mix never ends, so only the start of it is
/// ever read -- the same limit [`crate::player::autoplay`] uses.
pub const PLAYLIST_ENTRIES: u32 = 200;

/// How many typed guesses wait for the running round at most; a game that is not read
/// quickly enough drops the extras instead of growing.
pub const GUESS_QUEUE: usize = 64;

/// Every server's running game, keyed by guild.
pub type Games = Arc<RwLock<HashMap<GuildId, Game>>>;

/// One game of guess the song in one server.
#[derive(Debug)]
pub struct Game {
    /// Which game this is, so the invocation that started it takes its own slot down and
    /// not a game that started while it was running.
    pub id: Uuid,
    /// The text channel the guesses are read from and the answers are posted in.
    pub channel: ChannelId,
    /// Who started it; they, or an administrator, may stop it.
    pub starter: UserId,
    /// Points per player. Kept here for the running game only -- Task 18 stores them.
    pub scores: HashMap<UserId, u32>,
    /// The song of the round in progress: its title and, when it has one, its artist.
    pub answer: Option<(String, Option<String>)>,
    /// What players type in [`Game::channel`]; the running round drains it.
    pub guesses: mpsc::Sender<Guess>,
    /// Set by `/guess stop`: a running round ends at once, and the game ends after the
    /// round it is in.
    pub stop: StopSignal,
    /// The `>gskip` votes of the round in progress, emptied at the start of every round.
    pub skip: SkipVotes,
}

/// `/guess stop`, so that a game can be ended while its rounds are being posted.
///
/// [`Notify`] alone only wakes the waiters of the moment, so a stop asked for between two
/// rounds would be lost; [`StopSignal::is_stopped`] keeps the request for those.
#[derive(Debug, Clone, Default)]
pub struct StopSignal {
    wake: Arc<Notify>,
    stopped: Arc<AtomicBool>,
}

impl StopSignal {
    /// Ask for the game to end, and wake the round that is running.
    pub fn request(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.wake.notify_waiters();
    }

    /// Whether the stop was asked for, so a game ends between rounds too.
    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Wait until [`Self::request()`].
    pub async fn wait(&self) {
        self.wake.notified().await
    }
}

/// The `>gskip` votes of the rounds, counted in the game because `>gskip` arrives from
/// another invocation than the round that has to read them.
///
/// A round checks the count before it waits and again after every wake, so a vote cast
/// between two checks is never lost.
#[derive(Debug, Clone, Default)]
pub struct SkipVotes {
    voters: Arc<Mutex<HashSet<UserId>>>,
    wake: Arc<Notify>,
}

impl SkipVotes {
    /// Count a vote and wake the round that is running. Returns how many there are now.
    pub async fn add(&self, voter: UserId) -> usize {
        // The guard is dropped before the wake: no lock is held across a wait.
        let votes = {
            let mut voters = self.voters.lock().await;
            voters.insert(voter);
            voters.len()
        };

        self.wake.notify_waiters();
        votes
    }

    /// How many votes there are.
    pub async fn count(&self) -> usize {
        self.voters.lock().await.len()
    }

    /// Empty the votes, at the start of every round.
    pub async fn clear(&self) {
        self.voters.lock().await.clear();
    }

    /// Wait until a vote lands.
    pub async fn wait(&self) {
        self.wake.notified().await
    }
}

/// What a player typed in the game's channel.
pub struct Guess {
    pub user: UserId,
    pub text: String,
}

/// A song a playlist offers: what plays, and how long it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Song {
    pub url: String,
    pub duration: Option<f64>,
}

/// A round argument that is not a number of rounds this game can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoundArgument {
    OutOfRange,
}

/// The rounds of a game: nothing typed is [`ROUNDS_DEFAULT`], a number outside
/// [`ROUNDS_MIN`]..=[`ROUNDS_MAX`] is [`RoundArgument::OutOfRange`].
pub fn parse_rounds(typed: Option<u32>) -> Result<u32, RoundArgument> {
    match typed {
        None => Ok(ROUNDS_DEFAULT),
        Some(rounds) if (ROUNDS_MIN..=ROUNDS_MAX).contains(&rounds) => Ok(rounds),
        Some(_) => Err(RoundArgument::OutOfRange),
    }
}

/// Feed a message to the server's running game.
///
/// Only the game's own channel counts, and only real players do: a bot's message would
/// score for a bot. A message that reaches nobody is dropped, so the gateway is never
/// held up by a game that is not there.
pub async fn on_message(games: &Games, message: &Message) {
    let Some(guild_id) = message.guild_id else {
        return;
    };
    if message.author.bot {
        return;
    }

    let text = message.content.trim();
    if text.is_empty() {
        return;
    }

    // One guard reads the channel and the queue; it is dropped before nothing is awaited.
    let running = {
        let games = games.read().await;
        games
            .get(&guild_id)
            .map(|game| (game.channel, game.guesses.clone()))
    };

    let Some((channel, sender)) = running else {
        return;
    };
    if channel != message.channel_id {
        return;
    }

    // A full queue means a round is not reading: the guess is dropped, not held for it.
    if sender
        .try_send(Guess {
            user: message.author.id,
            text: text.to_owned(),
        })
        .is_err()
    {
        tracing::debug!("the guess queue is full, the guess was dropped");
    }
}

/// The songs a flat playlist extract offers, live ones left out: a stream has no clip in
/// it, so there is nothing to guess.
pub fn songs(info: &serde_json::Value) -> Vec<Song> {
    entries_of(info)
        .into_iter()
        .filter(|entry| !is_live(entry))
        .filter_map(song_of)
        .collect()
}

/// An unplayed song of a playlist, chosen at random, so a game does not walk the list in
/// order. `None` when every song has already been played.
pub fn next_song<'a>(
    songs: &'a [Song],
    played: &HashSet<String>,
    rng: &mut impl Rng,
) -> Option<&'a Song> {
    let left: Vec<&Song> = songs
        .iter()
        .filter(|song| !played.contains(&song.url))
        .collect();

    left.choose(rng).copied()
}

/// The scoreboard: one line per player, most points first, ties by name.
pub fn scoreboard(entries: &[(&str, u32)]) -> String {
    if entries.is_empty() {
        return "Chưa có ai ghi điểm hết. `<:pepe_suicide:758735705882361887>`".to_owned();
    }

    let mut sorted: Vec<(&str, u32)> = entries.to_vec();
    sorted.sort_by(|(left_name, left), (right_name, right)| {
        right.cmp(left).then_with(|| left_name.cmp(right_name))
    });

    sorted
        .iter()
        .enumerate()
        .map(|(rank, (name, points))| format!("{}. {} — {} điểm", rank + 1, name, points))
        .collect::<Vec<_>>()
        .join("\n")
}

fn entries_of(info: &serde_json::Value) -> Vec<&serde_json::Value> {
    match info.get("entries").and_then(serde_json::Value::as_array) {
        Some(entries) => entries.iter().collect(),
        // yt-dlp answers with a single entry when the link is one video.
        None => vec![info],
    }
}

/// Whether a playlist entry is a stream: yt-dlp's own live flag.
fn is_live(entry: &serde_json::Value) -> bool {
    entry.get("is_live").and_then(serde_json::Value::as_bool) == Some(true)
}

fn song_of(entry: &serde_json::Value) -> Option<Song> {
    let url = entry.get("url").and_then(serde_json::Value::as_str)?;

    Some(Song {
        url: url.to_owned(),
        // A flat entry has no duration for a stream, and sometimes not for a premiere.
        duration: entry.get("duration").and_then(serde_json::Value::as_f64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn rounds_default_and_range() {
        assert_eq!(parse_rounds(None), Ok(ROUNDS_DEFAULT));
        assert_eq!(parse_rounds(Some(1)), Ok(1));
        assert_eq!(parse_rounds(Some(30)), Ok(30));
        assert_eq!(parse_rounds(Some(0)), Err(RoundArgument::OutOfRange));
        assert_eq!(parse_rounds(Some(31)), Err(RoundArgument::OutOfRange));
    }

    #[test]
    fn a_flat_playlist_becomes_songs_and_a_live_one_is_skipped() {
        let info = serde_json::json!({
            "entries": [
                { "url": "https://www.youtube.com/watch?v=a", "duration": 240.0 },
                { "url": "https://www.youtube.com/watch?v=live", "duration": null, "is_live": true },
                { "url": "https://www.youtube.com/watch?v=b", "duration": null },
                { "duration": 100.0 }
            ]
        });

        assert_eq!(
            songs(&info),
            vec![
                Song {
                    url: "https://www.youtube.com/watch?v=a".to_owned(),
                    duration: Some(240.0)
                },
                Song {
                    url: "https://www.youtube.com/watch?v=b".to_owned(),
                    duration: None
                },
            ]
        );
    }

    #[test]
    fn only_unplayed_songs_are_offered() {
        let songs = vec![
            Song {
                url: "a".to_owned(),
                duration: None,
            },
            Song {
                url: "b".to_owned(),
                duration: None,
            },
        ];
        let played = HashSet::from(["a".to_owned()]);
        let mut rng = rand::rng();

        assert_eq!(next_song(&songs, &played, &mut rng), Some(&songs[1]));

        let all = HashSet::from(["a".to_owned(), "b".to_owned()]);
        assert!(next_song(&songs, &all, &mut rng).is_none());
    }

    #[tokio::test]
    async fn a_stop_wakes_a_waiting_round_and_is_remembered() {
        let stop = StopSignal::default();
        assert!(!stop.is_stopped());

        // What a running round does: wait, and be woken by the stop.
        let waiting = {
            let stop = stop.clone();
            tokio::spawn(async move { stop.wait().await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;

        stop.request();

        tokio::time::timeout(Duration::from_millis(200), waiting)
            .await
            .expect("a running round was woken")
            .unwrap();

        // A stop asked for between two rounds is still found by the game.
        assert!(stop.is_stopped());
    }

    #[test]
    fn the_scoreboard_is_sorted_and_empty() {
        assert_eq!(
            scoreboard(&[("Tam", 1), ("Bach", 3), ("An", 1)]),
            "1. Bach — 3 điểm\n2. An — 1 điểm\n3. Tam — 1 điểm"
        );
        assert!(scoreboard(&[]).contains("Chưa có ai"));
    }
}
