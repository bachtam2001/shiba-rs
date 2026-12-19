use super::config::GuildConfig;
use crate::{models::playlist::Playlist, player::filters::Filters, ytdl::YouTubeDl};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// How many played songs a server remembers, the history [`push_history`] keeps and
/// `/back` reads. Long enough to go back through a queue, short enough that a long
/// session does not grow forever.
pub const HISTORY_LIMIT: usize = 50;

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct GuildData {
    pub config: GuildConfig,
    pub playlist: Playlist,
    /// The songs this server already played, the most recent one last.
    ///
    /// Kept in memory only: the history is "what played while the bot was up", so a
    /// restart starts it empty rather than replaying a song from yesterday.
    #[serde(skip)]
    pub history: VecDeque<YouTubeDl>,
    /// The audio effects this server has on, in the order they were turned on.
    ///
    /// Kept in memory only, like the history: they are what this session listens with, so
    /// a restart starts from no effects. They carry over to the next songs of the queue.
    #[serde(skip)]
    pub filters: Filters,
}

/// Remember `track` as played, keeping only the newest [`HISTORY_LIMIT`] songs.
pub fn push_history(history: &mut VecDeque<YouTubeDl>, track: YouTubeDl) {
    history.push_back(track);

    while history.len() > HISTORY_LIMIT {
        history.pop_front();
    }
}

impl GuildData {
    /// What the end of a track leaves behind in this server: what plays next and what is
    /// now in the queue and the history. See [`after_end`](crate::player::after_end),
    /// which does the decision; this takes both halves as one borrow of the server.
    pub fn after_end(&mut self, current: &YouTubeDl) -> crate::player::AfterEnd {
        let repeat = self.config.repeat;

        self.playlist.after_end(repeat, current, &mut self.history)
    }
}

/// Move the queued song at position `from` to position `to`, both counted from 1, and
/// report whether it moved. Both positions have to be inside the queue, and moving a
/// song onto its own place is fine -- it just does nothing.
///
/// Generic over the item so a queue of anything can be reordered, and off
/// [`Playlist`](crate::models::playlist::Playlist): the queue primes its own front on
/// every mutation, so a command moves songs through it and not through a raw deque.
pub fn move_item<T>(list: &mut VecDeque<T>, from: usize, to: usize) -> bool {
    if from == 0 || to == 0 || from > list.len() || to > list.len() {
        return false;
    }

    match list.remove(from - 1) {
        Some(item) => {
            list.insert(to - 1, item);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str) -> YouTubeDl {
        YouTubeDl::new(format!("https://youtu.be/{name}"))
    }

    /// The history is what `/back` reads, so only the newest songs are worth keeping,
    /// and the most recent one is the last.
    #[test]
    fn the_history_keeps_only_the_newest_fifty() {
        let mut history = VecDeque::new();

        for index in 0..80 {
            push_history(&mut history, track(&index.to_string()));
        }

        assert_eq!(history.len(), HISTORY_LIMIT, "the history stops growing");
        assert_eq!(
            history.front().map(YouTubeDl::url),
            Some("https://youtu.be/30"),
            "the oldest song is the one that fell out"
        );
        assert_eq!(
            history.back().map(YouTubeDl::url),
            Some("https://youtu.be/79"),
            "the newest song is last"
        );
    }

    /// `/move` first-to-last and last-to-first put the song on the other end.
    #[test]
    fn moving_to_the_other_end_moves_the_song() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        assert!(move_item(&mut queue, 1, 3));
        assert_eq!(
            queue.iter().map(YouTubeDl::url).collect::<Vec<_>>(),
            vec![
                "https://youtu.be/b",
                "https://youtu.be/c",
                "https://youtu.be/a"
            ],
            "the first song is now last"
        );

        assert!(move_item(&mut queue, 3, 1));
        assert_eq!(
            queue.iter().map(YouTubeDl::url).collect::<Vec<_>>(),
            vec![
                "https://youtu.be/a",
                "https://youtu.be/b",
                "https://youtu.be/c"
            ],
            "moving it back puts the queue as it was"
        );
    }

    /// A song moved onto its own position stays where it is, and that is not an error.
    #[test]
    fn moving_onto_itself_keeps_the_queue() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        assert!(move_item(&mut queue, 2, 2));
        assert_eq!(queue.len(), 3, "nothing was lost");
        assert_eq!(queue[1].url(), "https://youtu.be/b");
    }

    /// Positions are 1-based and inside the queue; anything else moves nothing.
    #[test]
    fn moving_out_of_range_moves_nothing() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        for (from, to) in [(0, 2), (2, 0), (1, 4), (4, 1), (0, 0)] {
            assert!(
                !move_item(&mut queue, from, to),
                "`{from}` to `{to}` is outside a queue of 3"
            );
        }

        assert_eq!(queue.len(), 3, "the queue is untouched");
        assert_eq!(queue[0].url(), "https://youtu.be/a");
        assert_eq!(queue[2].url(), "https://youtu.be/c");
    }

    /// An empty queue has no position to move.
    #[test]
    fn moving_in_an_empty_queue_moves_nothing() {
        let mut queue = VecDeque::<YouTubeDl>::new();

        assert!(!move_item(&mut queue, 1, 1));
    }
}
