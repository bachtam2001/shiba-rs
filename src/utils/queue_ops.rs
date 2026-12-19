//! Pure queue edits, behind the commands that cut songs out of the queue or trade two
//! of their places.
//!
//! Each one works on the raw [`VecDeque`] and answers how many songs went, so it can be
//! tested on its own: [`Playlist`](crate::models::playlist::Playlist) is the same list
//! plus a background prefetch on every mutation, which needs a runtime. Its methods run
//! these over the wrapped deque and prime whatever lands at the front.

use crate::ytdl::YouTubeDl;
use serenity::all::UserId;
use std::collections::{HashSet, VecDeque};

/// Drop the last song of the queue. An empty queue has nothing to take, so it
/// answers 0.
pub fn remove_last(queue: &mut VecDeque<YouTubeDl>) -> usize {
    usize::from(queue.pop_back().is_some())
}

/// Drop every song whose URL was already queued earlier, keeping the first of each.
pub fn remove_dupes(queue: &mut VecDeque<YouTubeDl>) -> usize {
    let before = queue.len();

    // The first of a URL is the one already in the set, so it is the one kept.
    let mut seen = HashSet::with_capacity(before);
    queue.retain(|item| seen.insert(item.url().to_owned()));

    before - queue.len()
}

/// Drop every song `user` asked for.
pub fn remove_by_user(queue: &mut VecDeque<YouTubeDl>, user: UserId) -> usize {
    let before = queue.len();

    queue.retain(|item| item.requester() != Some(user));

    before - queue.len()
}

/// Drop every song requested by someone who is no longer in `present`.
///
/// A song with no known requester -- saved before the field existed, or picked by
/// autoplay -- stays, since there is nobody whose leaving could have orphaned it.
pub fn remove_absent(queue: &mut VecDeque<YouTubeDl>, present: &HashSet<UserId>) -> usize {
    let before = queue.len();

    queue.retain(|item| item.requester().is_none_or(|user| present.contains(&user)));

    before - queue.len()
}

/// Exchange the songs at positions `from` and `to`, both counted from 1, and report
/// whether they traded places. Both have to be inside the queue; swapping a song with
/// itself is fine and just does nothing.
pub fn swap(queue: &mut VecDeque<YouTubeDl>, from: usize, to: usize) -> bool {
    if from == 0 || to == 0 || from > queue.len() || to > queue.len() {
        return false;
    }

    // `get_mut` twice at once is not possible, so the two songs are copied into their
    // other place; a queued song is a few Arcs, so this is cheap.
    let (left, right) = (from - 1, to - 1);
    let (a, b) = (queue[left].clone(), queue[right].clone());
    queue[left] = b;
    queue[right] = a;

    true
}

/// Turn the queue around: the last song becomes the first, and the first the last.
pub fn reverse(queue: &mut VecDeque<YouTubeDl>) {
    // `make_contiguous` gives the deque's own buffer, which is what has a `reverse`.
    queue.make_contiguous().reverse();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str) -> YouTubeDl {
        YouTubeDl::new(format!("https://youtu.be/{name}"))
    }

    fn track_by(name: &str, user: UserId) -> YouTubeDl {
        track(name).requested_by(user)
    }

    fn urls(queue: &VecDeque<YouTubeDl>) -> Vec<String> {
        queue
            .iter()
            .map(YouTubeDl::url)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn removing_the_last_song_drops_one_and_reports_it() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        assert_eq!(remove_last(&mut queue), 1, "one song was removed");
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/a", "https://youtu.be/b"]
        );

        assert_eq!(
            remove_last(&mut queue),
            1,
            "the second-to-last song goes too"
        );
        assert_eq!(urls(&queue), vec!["https://youtu.be/a"]);

        assert_eq!(remove_last(&mut queue), 1, "the last one goes too");
        assert!(queue.is_empty());

        assert_eq!(
            remove_last(&mut queue),
            0,
            "an empty queue has nothing left to take"
        );
    }

    #[test]
    fn removing_the_dupes_keeps_the_first_of_every_url() {
        let mut queue = VecDeque::from([
            track("a"),
            track("b"),
            track("a"),
            track("c"),
            track("b"),
            track("a"),
        ]);

        assert_eq!(
            remove_dupes(&mut queue),
            3,
            "three songs were the same again"
        );
        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/a",
                "https://youtu.be/b",
                "https://youtu.be/c"
            ],
            "the first of each is what stayed, in order"
        );

        assert_eq!(
            remove_dupes(&mut queue),
            0,
            "nothing is a duplicate twice over"
        );
    }

    #[test]
    fn removing_by_user_drops_every_song_that_person_asked_for() {
        let requester = UserId::new(222_222_222_222_222_222);
        let other = UserId::new(111_111_111_111_111_111);
        let mut queue = VecDeque::from([
            track_by("a", requester),
            track("b"),
            track_by("c", requester),
            track_by("d", other),
        ]);

        assert_eq!(
            remove_by_user(&mut queue, requester),
            2,
            "both of that person's songs went"
        );
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/b", "https://youtu.be/d"],
            "the rest of the queue is untouched"
        );

        assert_eq!(
            remove_by_user(&mut queue, requester),
            0,
            "nothing of theirs is left"
        );
    }

    /// A song with no requester -- one saved before the field existed, or picked by
    /// autoplay -- belongs to nobody in the channel, so it stays whatever the channel
    /// holds.
    #[test]
    fn removing_the_absent_keeps_songs_nobody_requested() {
        let here = UserId::new(111_111_111_111_111_111);
        let gone = UserId::new(222_222_222_222_222_222);
        let present = HashSet::from([here]);

        let mut queue = VecDeque::from([
            track_by("here", here),
            track_by("gone", gone),
            track("autoplay"),
            track_by("gone-again", gone),
        ]);

        assert_eq!(
            remove_absent(&mut queue, &present),
            2,
            "the two songs of the person who left went"
        );
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/here", "https://youtu.be/autoplay"],
            "the songs of people still listening, and the one nobody requested, stayed"
        );

        assert_eq!(
            remove_absent(&mut queue, &HashSet::new()),
            1,
            "an empty channel takes the song of the person still in it"
        );
        assert_eq!(
            urls(&queue),
            vec!["https://youtu.be/autoplay"],
            "but not the song nobody requested"
        );
    }

    #[test]
    fn swapping_two_positions_exchanges_the_songs() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        assert!(swap(&mut queue, 1, 3), "the two ends trade places");
        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/c",
                "https://youtu.be/b",
                "https://youtu.be/a"
            ]
        );

        assert!(
            swap(&mut queue, 2, 2),
            "a song swapped with itself is not an error"
        );
        assert_eq!(urls(&queue), urls(&queue));

        assert!(
            swap(&mut queue, 3, 1),
            "swapping them back puts the queue as it was"
        );
        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/a",
                "https://youtu.be/b",
                "https://youtu.be/c"
            ]
        );
    }

    #[test]
    fn swapping_out_of_range_swaps_nothing() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        for (from, to) in [(0, 2), (2, 0), (1, 4), (4, 1), (0, 0), (2, 5)] {
            assert!(
                !swap(&mut queue, from, to),
                "`{from}` and `{to}` are outside a queue of 3"
            );
        }

        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/a",
                "https://youtu.be/b",
                "https://youtu.be/c"
            ],
            "the queue is untouched"
        );

        assert!(!swap(&mut VecDeque::<YouTubeDl>::new(), 1, 1));
    }

    /// `/reverse` turns the queue around, so the song that was last is the one that plays
    /// next.
    #[test]
    fn reversing_turns_the_queue_around() {
        let mut queue = VecDeque::from([track("a"), track("b"), track("c")]);

        reverse(&mut queue);

        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/c",
                "https://youtu.be/b",
                "https://youtu.be/a"
            ],
            "the order is the other way round"
        );

        // Turning it around twice puts the queue back as it was.
        reverse(&mut queue);

        assert_eq!(
            urls(&queue),
            vec![
                "https://youtu.be/a",
                "https://youtu.be/b",
                "https://youtu.be/c"
            ]
        );
    }

    /// A queue of no songs, or of one, has no order to turn around.
    #[test]
    fn reversing_a_queue_of_none_or_one_leaves_it_alone() {
        let mut empty = VecDeque::<YouTubeDl>::new();
        reverse(&mut empty);
        assert!(empty.is_empty());

        let mut one = VecDeque::from([track("only")]);
        reverse(&mut one);
        assert_eq!(urls(&one), vec!["https://youtu.be/only"]);
    }
}
