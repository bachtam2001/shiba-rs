//! The idle leave: how long Shiba waits in a voice channel it has nothing to play.
//!
//! The old bot waited three minutes for a song to be added to the queue and only
//! disconnected when that wait ran out (`music_bot.py`, `async_timeout.timeout(180)`),
//! so an empty queue left the channel on a delay rather than at once. The delay is
//! [`IDLE_LEAVE`] here, and the decision that ends it lives in [`idle_leave`] so it can
//! be tested without a voice connection.

use crate::player::PlayContext;
use serenity::all::GuildId;
use songbird::Call;
use std::{collections::HashMap, sync::Arc, time::Instant};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Duration, sleep};

/// Shiba's idle time: the wait for the next song before leaving.
pub const IDLE_LEAVE: Duration = Duration::from_secs(180);

/// Whether the channel is idle long enough to leave: nothing queued, nothing playing, and
/// [`IDLE_LEAVE`] of nothing happening. Each of the three has to hold -- a song that
/// started, a queue that got a song, or a shorter wait all keep the bot in the channel.
pub fn idle_leave(queue_empty: bool, playing: bool, idle: Duration) -> bool {
    queue_empty && !playing && idle >= IDLE_LEAVE
}

/// Every server's running idle countdown, so the next song can cancel it. Session only:
/// a restart has nothing playing yet, so nothing is left to leave from.
#[derive(Clone, Debug, Default)]
pub struct IdleLeaves(Arc<Mutex<HashMap<GuildId, JoinHandle<()>>>>);

impl IdleLeaves {
    /// Start the countdown for one server, replacing the one it may already have.
    ///
    /// The leave happens only if the state is still idle [`IDLE_LEAVE`] later. `live` is
    /// whether the stream that emptied the queue was a live one: a live stream does not end
    /// on its own, so an empty queue behind it is not a quiet channel to leave.
    pub async fn schedule(&self, ctx: &PlayContext, call: Arc<Mutex<Call>>, live: bool) {
        let started = Instant::now();
        let ctx = ctx.clone();

        let handle = tokio::spawn(async move {
            sleep(IDLE_LEAVE).await;

            // The state is read again here: a song queued, played or started in the wait
            // decides, not the queue as it was when the countdown began.
            let queue_empty = {
                let guild_data = ctx.data.entry(ctx.guild_id).or_default();
                let empty = guild_data.playlist.is_empty();
                // The DashMap guard is dropped before anything below is awaited.
                drop(guild_data);
                empty
            };
            // The read guards are scoped, so each one is gone before the next await.
            let playing = {
                let playing = ctx.playing.read().await;
                playing.contains_key(&ctx.guild_id)
            };
            let game = {
                let games = ctx.games.read().await;
                games.contains_key(&ctx.guild_id)
            };

            if !idle_leave(queue_empty, playing, started.elapsed()) {
                tracing::debug!(queue_empty, playing, "the channel is not idle any more");
                return;
            }
            if live || game {
                tracing::debug!(
                    live,
                    game,
                    "a live stream or a game keeps the bot in the channel"
                );
                return;
            }

            let mut call = call.lock().await;
            super::leave(&mut call, ctx.guild_id).await;
        });

        // Inserted first and aborted after, so a second schedule can never leave an
        // orphan behind that fires once the newer one has already left.
        let replaced = self.0.lock().await.insert(ctx.guild_id, handle);
        if let Some(replaced) = replaced {
            replaced.abort();
        }
    }

    /// Stop this server's countdown, if one is running. Called by everything that starts
    /// playback and by every leave, so a timer never fires for a channel the bot is out of.
    pub async fn cancel(&self, guild: GuildId) {
        if let Some(handle) = self.0.lock().await.remove(&guild) {
            handle.abort();
            tracing::debug!("cancelled the idle leave");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IDLE_LEAVE, idle_leave};
    use std::time::Duration;

    /// Shiba waited three minutes, so a shorter wait leaves nobody behind.
    #[test]
    fn a_shorter_wait_does_not_leave() {
        assert!(!idle_leave(true, false, Duration::from_secs(179)));
        assert!(!idle_leave(true, false, Duration::from_secs(60)));
    }

    /// Three minutes of an empty queue, with nothing playing, is when the bot leaves.
    #[test]
    fn an_empty_queue_that_stayed_empty_leaves() {
        assert!(idle_leave(true, false, IDLE_LEAVE));
        assert!(idle_leave(true, false, IDLE_LEAVE + Duration::from_secs(5)));
    }

    /// A song playing, or a song still queued, keeps the bot in the channel.
    #[test]
    fn a_playing_or_queued_channel_keeps_the_bot() {
        assert!(!idle_leave(false, false, IDLE_LEAVE));
        assert!(!idle_leave(true, true, IDLE_LEAVE));
        assert!(!idle_leave(false, true, IDLE_LEAVE));
    }
}
