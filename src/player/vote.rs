//! Vote skip, as Shiba had it: the requester skips at once, anyone else votes.
//!
//! A skip needs a majority of the non-bot listeners in the bot's channel, and never
//! more than three votes. The votes themselves live with the playing track
//! ([`Playing::skip_votes`](crate::models::playing::Playing)), so they reset with
//! every song; this module holds only the counting.

use serenity::all::UserId;
use std::collections::HashSet;

/// The most votes a skip ever asks for, whatever the channel size.
const MAX_VOTES: usize = 3;

/// How many votes a skip of a channel with `listeners` non-bot members needs.
///
/// A majority of the listeners, capped at three: a full channel would otherwise ask
/// for more votes than Shiba ever needed.
pub fn votes_needed(listeners: usize) -> usize {
    (listeners / 2 + 1).clamp(1, MAX_VOTES)
}

/// What one skip vote did.
#[derive(Debug, PartialEq, Eq)]
pub enum SkipVote {
    /// The song is skipped: it was the requester's vote, or the count reached what
    /// the channel needs.
    Skip,
    /// A vote was counted, and the skip needs more.
    Counted { votes: usize, needed: usize },
    /// This person already voted for this song.
    AlreadyVoted { votes: usize, needed: usize },
}

/// Count `voter`'s vote on the song currently playing.
///
/// `votes` is that song's vote set, `requester` the track's requester (if one is
/// known -- a track queued before this field existed has none), and `listeners` the
/// non-bot members of the bot's channel. Votes cast by people who have since left
/// the channel do not count towards the total.
pub fn cast(
    votes: &mut HashSet<UserId>,
    voter: UserId,
    requester: Option<UserId>,
    listeners: &HashSet<UserId>,
) -> SkipVote {
    // The requester's own skip needs no vote, and a track whose requester is not known
    // -- one queued before this field existed -- is skipped by anyone.
    if requester.is_none_or(|requester| requester == voter) {
        return SkipVote::Skip;
    }

    let already_voted = !votes.insert(voter);
    let votes = counted(votes, listeners);
    let needed = votes_needed(listeners.len());

    if already_voted {
        SkipVote::AlreadyVoted { votes, needed }
    } else if votes >= needed {
        SkipVote::Skip
    } else {
        SkipVote::Counted { votes, needed }
    }
}

/// The votes that count: only those cast by people still in the bot's channel.
fn counted(votes: &HashSet<UserId>, listeners: &HashSet<UserId>) -> usize {
    votes
        .iter()
        .filter(|voter| listeners.contains(voter))
        .count()
}

#[cfg(test)]
mod tests {
    use super::{SkipVote, cast, votes_needed};
    use serenity::all::UserId;
    use std::collections::HashSet;

    fn user(id: u64) -> UserId {
        UserId::new(id)
    }

    #[test]
    fn a_majority_of_listeners_needs_at_most_three_votes() {
        let cases = [(1, 1), (2, 2), (3, 2), (4, 3), (5, 3), (20, 3)];
        for (listeners, needed) in cases {
            assert_eq!(votes_needed(listeners), needed, "for {listeners} listeners");
        }
    }

    #[test]
    fn the_requester_skips_at_once() {
        let requester = user(1);
        let listeners = HashSet::from([requester, user(2), user(3)]);

        assert_eq!(
            cast(&mut HashSet::new(), requester, Some(requester), &listeners),
            SkipVote::Skip
        );
    }

    #[test]
    fn a_song_with_no_known_requester_skips_at_once() {
        // A track queued before `requester` existed has none, so anybody's skip works.
        let listeners = HashSet::from([user(1), user(2), user(3)]);

        assert_eq!(
            cast(&mut HashSet::new(), user(1), None, &listeners),
            SkipVote::Skip
        );
    }

    #[test]
    fn votes_count_until_the_channel_needs_enough() {
        let listeners = HashSet::from([user(1), user(2), user(3), user(4)]);
        let mut votes = HashSet::new();

        assert_eq!(
            cast(&mut votes, user(2), Some(user(1)), &listeners),
            SkipVote::Counted {
                votes: 1,
                needed: 3
            }
        );
        assert_eq!(
            cast(&mut votes, user(3), Some(user(1)), &listeners),
            SkipVote::Counted {
                votes: 2,
                needed: 3
            }
        );
        assert_eq!(
            cast(&mut votes, user(4), Some(user(1)), &listeners),
            SkipVote::Skip
        );
    }

    #[test]
    fn a_second_vote_by_one_person_is_already_voted() {
        let listeners = HashSet::from([user(1), user(2), user(3), user(4)]);
        let mut votes = HashSet::new();

        cast(&mut votes, user(2), Some(user(1)), &listeners);

        assert_eq!(
            cast(&mut votes, user(2), Some(user(1)), &listeners),
            SkipVote::AlreadyVoted {
                votes: 1,
                needed: 3
            }
        );
    }

    #[test]
    fn votes_from_people_who_left_the_channel_do_not_count() {
        // Four votes are recorded, two by people no longer in the channel, so only the
        // two live ones are counted towards the three this channel needs.
        let listeners = HashSet::from([user(2), user(3), user(4), user(5)]);
        let mut votes = HashSet::from([user(8), user(9), user(2)]);

        assert_eq!(
            cast(&mut votes, user(3), Some(user(1)), &listeners),
            SkipVote::Counted {
                votes: 2,
                needed: 3
            }
        );
    }
}
