//! What one server listened to, and what its players scored at guess the song
//! (Jockie group H).
//!
//! The `plays` and `guess_points` tables come from Task 8b. Every song that starts
//! playing is one row, kept for good, so `>topsongs` can count a week, a month or
//! everything; guess points are one row per person per server, added to every time a round
//! is won. Discord ids go in as `i64` by the same bit cast the rest of [`crate::db`] uses,
//! so an id above `i64::MAX` survives.

use crate::db::{bitcast, uncast};
use serenity::all::{GuildId, UserId};
use sqlx::{Row, sqlite::SqlitePool};

/// The timestamp `>topsongs all` counts from: every play is after it.
pub const ALL_TIME: i64 = 0;

/// One day in seconds, so a window is a number of days back from now.
pub const DAY: i64 = 86_400;

/// How many of a person's top songs a profile lists.
pub const PROFILE_TOP: i64 = 5;

const NEW_PLAY: &str =
    "INSERT INTO plays (guild_id, at, url, title, requester, secs) VALUES (?, ?, ?, ?, ?, ?)";

/// One server's most played songs since `since`, by link.
///
/// The plays are grouped by `url`, so the same song is one entry with however many times it
/// was played. Its title is the title of its newest play, which SQLite gives for a bare
/// column when the query also takes `MAX(at)` over the same group: a song that was renamed
/// shows under the name it was last played under.
///
/// `? IS NULL OR requester = ?` keeps one query for a server and for one person of it; a
/// play nobody asked for -- autoplay, or a queue saved before the field existed -- has
/// `requester` `NULL` and is in the server's list and in nobody's profile.
const TOP_OF: &str = concat!(
    "SELECT url, title, COUNT(*) AS times, MAX(at) AS newest FROM plays ",
    "WHERE guild_id = ? AND at >= ? AND (? IS NULL OR requester = ?) ",
    "GROUP BY url ORDER BY times DESC, newest DESC, title COLLATE NOCASE LIMIT ?",
);

/// What one person asked for, and how long of it there was.
const LISTENED_BY: &str = concat!(
    "SELECT COUNT(*) AS requested, COALESCE(SUM(secs), 0) AS listened ",
    "FROM plays WHERE guild_id = ? AND requester = ?",
);

const ADD_POINTS: &str = concat!(
    "INSERT INTO guess_points (guild_id, user_id, points) VALUES (?, ?, ?) ",
    "ON CONFLICT (guild_id, user_id) DO UPDATE SET points = points + excluded.points",
);

const POINTS_OF: &str = "SELECT points FROM guess_points WHERE guild_id = ? AND user_id = ?";

const TOP_POINTS: &str = concat!(
    "SELECT user_id, points FROM guess_points WHERE guild_id = ? ",
    "ORDER BY points DESC, user_id LIMIT ?",
);

/// One song that started playing, as the `plays` row keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    /// When it started, a unix timestamp.
    pub at: i64,
    pub url: String,
    pub title: String,
    /// Whoever asked for it, when that is known.
    pub requester: Option<UserId>,
    /// How long it is, in seconds: nothing for a live stream.
    pub secs: u32,
}

/// One person's profile: what they asked for, how long of it there was, and their top
/// songs.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub requested: i64,
    pub listened_secs: i64,
    pub top: Vec<(String, i64)>,
}

/// The seconds of a song that started: its duration rounded. A live stream has no length,
/// so it counts as none.
pub fn played_secs(duration: Option<f64>) -> u32 {
    // The cast saturates, so a nonsense duration lands on 0 rather than wrapping around.
    duration.map(|secs| secs.round() as u32).unwrap_or(0)
}

/// Remember one song that started playing in one server. Every play is kept.
pub async fn log_play(pool: &SqlitePool, guild: GuildId, play: &Play) -> Result<(), sqlx::Error> {
    sqlx::query(NEW_PLAY)
        .bind(bitcast(guild.get()))
        .bind(play.at)
        .bind(&play.url)
        .bind(&play.title)
        .bind(play.requester.map(|who| bitcast(who.get())))
        .bind(i64::from(play.secs))
        .execute(pool)
        .await?;

    Ok(())
}

/// The most played songs of one server since `since`, `n` of them, each as a title and how
/// many times it was played.
pub async fn top_songs(
    pool: &SqlitePool,
    guild: GuildId,
    since: i64,
    n: i64,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    top_where(pool, guild, since, n, None).await
}

/// The most played songs one person asked for, since `since`, `n` of them.
pub async fn top_songs_of(
    pool: &SqlitePool,
    guild: GuildId,
    user: UserId,
    since: i64,
    n: i64,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    top_where(pool, guild, since, n, Some(user)).await
}

async fn top_where(
    pool: &SqlitePool,
    guild: GuildId,
    since: i64,
    n: i64,
    requester: Option<UserId>,
) -> Result<Vec<(String, i64)>, sqlx::Error> {
    let who = requester.map(|who| bitcast(who.get()));

    let rows = sqlx::query(TOP_OF)
        .bind(bitcast(guild.get()))
        .bind(since)
        .bind(who)
        .bind(who)
        .bind(n)
        .fetch_all(pool)
        .await?;

    rows.into_iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("title")?,
                row.try_get::<i64, _>("times")?,
            ))
        })
        .collect()
}

/// One person's profile in one server: the songs they asked for, the length of them, and the
/// [`PROFILE_TOP`] most played of them.
pub async fn profile(
    pool: &SqlitePool,
    guild: GuildId,
    user: UserId,
) -> Result<Profile, sqlx::Error> {
    let who = bitcast(user.get());

    let counted: (i64, i64) = sqlx::query_as(LISTENED_BY)
        .bind(bitcast(guild.get()))
        .bind(who)
        .fetch_one(pool)
        .await?;

    let top = top_where(pool, guild, ALL_TIME, PROFILE_TOP, Some(user)).await?;

    Ok(Profile {
        requested: counted.0,
        listened_secs: counted.1,
        top,
    })
}

/// Add `points` to what one person already has in one server, at guess the song.
pub async fn add_points(
    pool: &SqlitePool,
    guild: GuildId,
    user: UserId,
    points: u32,
) -> Result<(), sqlx::Error> {
    sqlx::query(ADD_POINTS)
        .bind(bitcast(guild.get()))
        .bind(bitcast(user.get()))
        .bind(i64::from(points))
        .execute(pool)
        .await?;

    Ok(())
}

/// How many guess-the-song points one person has in one server; nothing, when they have
/// never played a round.
pub async fn points_of(
    pool: &SqlitePool,
    guild: GuildId,
    user: UserId,
) -> Result<i64, sqlx::Error> {
    let row = sqlx::query(POINTS_OF)
        .bind(bitcast(guild.get()))
        .bind(bitcast(user.get()))
        .fetch_optional(pool)
        .await?;

    Ok(row.map_or(0, |row| row.try_get::<i64, _>("points").unwrap_or_default()))
}

/// The most points of one server, most first, `n` of them, each as a person and their
/// points.
pub async fn leaderboard(
    pool: &SqlitePool,
    guild: GuildId,
    n: i64,
) -> Result<Vec<(UserId, i64)>, sqlx::Error> {
    let rows = sqlx::query(TOP_POINTS)
        .bind(bitcast(guild.get()))
        .bind(n)
        .fetch_all(pool)
        .await?;

    rows.into_iter()
        .map(|row| {
            Ok((
                UserId::new(uncast(row.try_get::<i64, _>("user_id")?)),
                row.try_get::<i64, _>("points")?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        ALL_TIME, DAY, Play, add_points, leaderboard, log_play, played_secs, points_of, profile,
        top_songs,
    };
    use serenity::all::{GuildId, UserId};

    /// Every test gets its own database, like [`crate::db`]'s tests.
    async fn db() -> sqlx::sqlite::SqlitePool {
        crate::db::open("sqlite::memory:")
            .await
            .expect("an in-memory database must open")
    }

    /// A fixed moment, so a window is measured against it and not against the clock.
    const NOW: i64 = 1_700_000_000;

    fn play(url: &str, title: &str, at: i64) -> Play {
        Play {
            at,
            url: url.to_owned(),
            title: title.to_owned(),
            requester: None,
            secs: 200,
        }
    }

    fn requested(url: &str, title: &str, who: UserId, at: i64, secs: u32) -> Play {
        Play {
            at,
            url: url.to_owned(),
            title: title.to_owned(),
            requester: Some(who),
            secs,
        }
    }

    /// A week is seven days: plays inside it are counted, one just past it is not.
    #[tokio::test]
    async fn a_week_window_counts_the_last_seven_days() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);

        // One song, played three times inside the week.
        for at in [NOW, NOW - 2 * DAY, NOW - 6 * DAY] {
            log_play(&pool, guild, &play("https://youtu.be/thrice", "Bài A", at))
                .await
                .expect("log a play");
        }
        // Outside the week, inside the month.
        log_play(
            &pool,
            guild,
            &play("https://youtu.be/older", "Bài B", NOW - 8 * DAY),
        )
        .await
        .expect("log a play");
        // Inside both windows.
        log_play(
            &pool,
            guild,
            &play("https://youtu.be/recent", "Bài C", NOW - 3 * DAY),
        )
        .await
        .expect("log a play");

        let week = top_songs(&pool, guild, NOW - 7 * DAY, 10)
            .await
            .expect("read the top songs");

        assert_eq!(
            week,
            vec![("Bài A".to_owned(), 3_i64), ("Bài C".to_owned(), 1_i64)],
            "the three plays of one song come first, and the eight-day-old one is not in a week"
        );

        let month = top_songs(&pool, guild, NOW - 30 * DAY, 10)
            .await
            .expect("read the top songs");
        assert_eq!(
            month,
            vec![
                ("Bài A".to_owned(), 3_i64),
                ("Bài C".to_owned(), 1_i64),
                ("Bài B".to_owned(), 1_i64),
            ],
            "a month is thirty days, so the eight-day-old play is counted, last of the ones played once"
        );

        let all = top_songs(&pool, guild, ALL_TIME, 10)
            .await
            .expect("read the top songs");
        assert_eq!(
            all, month,
            "every play is kept, so nothing older than a month is missing"
        );
    }

    /// A month is thirty days.
    #[tokio::test]
    async fn a_month_window_counts_the_last_thirty_days() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);

        log_play(
            &pool,
            guild,
            &play("https://youtu.be/a", "A", NOW - 29 * DAY),
        )
        .await
        .expect("log a play");
        log_play(
            &pool,
            guild,
            &play("https://youtu.be/b", "B", NOW - 31 * DAY),
        )
        .await
        .expect("log a play");

        let month = top_songs(&pool, guild, NOW - 30 * DAY, 10)
            .await
            .expect("read the top songs");
        assert_eq!(month, vec![("A".to_owned(), 1_i64)]);

        let all = top_songs(&pool, guild, ALL_TIME, 10)
            .await
            .expect("read the top songs");
        assert_eq!(all.len(), 2, "both plays are kept for `>topsongs all`");
    }

    /// A top counts by link, so the same song is one entry with however many times it was
    /// played, and it is shown under the name it was last played under.
    #[tokio::test]
    async fn a_song_is_counted_once_and_shown_under_its_newest_title() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);

        log_play(
            &pool,
            guild,
            &play("https://youtu.be/one", "Tên cũ", NOW - 5 * DAY),
        )
        .await
        .expect("log a play");
        log_play(&pool, guild, &play("https://youtu.be/one", "Tên mới", NOW))
            .await
            .expect("log the same song again");

        let top = top_songs(&pool, guild, ALL_TIME, 10)
            .await
            .expect("read the top songs");

        assert_eq!(
            top,
            vec![("Tên mới".to_owned(), 2_i64)],
            "one entry, two times, and the title of the newest play"
        );
    }

    /// Every server keeps its own history, and a top is capped at how many were asked for.
    #[tokio::test]
    async fn the_top_of_one_server_stays_inside_it_and_how_many_was_asked_for() {
        let pool = db().await;
        let one = GuildId::new(111111111111111111);
        let two = GuildId::new(222222222222222222);

        log_play(&pool, one, &play("https://youtu.be/a", "A", NOW))
            .await
            .expect("log a play");
        log_play(&pool, one, &play("https://youtu.be/b", "B", NOW))
            .await
            .expect("log a play");
        log_play(&pool, two, &play("https://youtu.be/c", "C", NOW))
            .await
            .expect("log a play");

        assert_eq!(
            top_songs(&pool, one, ALL_TIME, 1)
                .await
                .expect("read the top"),
            vec![("A".to_owned(), 1_i64)],
            "only as many as were asked for, and the plays tie on time, so the names decide"
        );
        assert_eq!(
            top_songs(&pool, two, ALL_TIME, 10)
                .await
                .expect("read the top"),
            vec![("C".to_owned(), 1_i64)],
            "another server has its own history"
        );
        assert!(
            top_songs(&pool, GuildId::new(3), ALL_TIME, 10)
                .await
                .expect("read the top")
                .is_empty(),
            "a server that never played anything has an empty top"
        );
    }

    /// A profile counts the songs one person asked for, the length of them and their top
    /// songs; the plays of anybody else are left out.
    #[tokio::test]
    async fn a_profile_is_the_songs_one_person_asked_for() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);
        let who = UserId::new(111111111111111111);
        let other = UserId::new(222222222222222222);

        log_play(
            &pool,
            guild,
            &requested("https://youtu.be/a", "A", who, NOW, 100),
        )
        .await
        .expect("log a play");
        log_play(
            &pool,
            guild,
            &requested("https://youtu.be/b", "B", who, NOW, 200),
        )
        .await
        .expect("log a play");
        // A play nobody asked for: autoplay, or a queue saved before the field existed.
        log_play(&pool, guild, &play("https://youtu.be/c", "C", NOW))
            .await
            .expect("log a play");
        log_play(
            &pool,
            guild,
            &requested("https://youtu.be/d", "D", other, NOW, 300),
        )
        .await
        .expect("log a play");

        let mine = profile(&pool, guild, who).await.expect("read a profile");

        assert_eq!(mine.requested, 2, "the songs this person asked for");
        assert_eq!(mine.listened_secs, 300, "the length of those songs");
        assert_eq!(
            mine.top,
            vec![("A".to_owned(), 1_i64), ("B".to_owned(), 1_i64)],
            "their own top songs, five at most"
        );

        let theirs = profile(&pool, guild, other).await.expect("read a profile");
        assert_eq!(theirs.requested, 1, "somebody else's profile is their own");
        assert_eq!(theirs.listened_secs, 300);
    }

    /// Somebody who never asked for a song has a profile, with nothing in it.
    #[tokio::test]
    async fn a_profile_of_somebody_who_asked_for_nothing_is_empty() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);
        let who = UserId::new(111111111111111111);

        let profile = profile(&pool, guild, who).await.expect("read a profile");

        assert_eq!(
            (profile.requested, profile.listened_secs, profile.top.len()),
            (0, 0, 0),
            "nothing was asked for, nothing was listened to, nothing is on top"
        );
    }

    /// Guess points are added to what a person already has, per server.
    #[tokio::test]
    async fn guess_points_accumulate_per_server() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);
        let who = UserId::new(111111111111111111);

        assert_eq!(points_of(&pool, guild, who).await.expect("read"), 0);

        add_points(&pool, guild, who, 3).await.expect("add points");
        add_points(&pool, guild, who, 4)
            .await
            .expect("add points again");

        assert_eq!(points_of(&pool, guild, who).await.expect("read"), 7);
        assert_eq!(
            points_of(&pool, GuildId::new(222222222222222222), who)
                .await
                .expect("read"),
            0,
            "points belong to the server they were scored in"
        );
    }

    /// The leaderboard is the most points first, capped at how many were asked for.
    #[tokio::test]
    async fn the_leaderboard_is_ordered_by_points() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);
        let other = GuildId::new(222222222222222222);

        let top = UserId::new(111111111111111111);
        let second = UserId::new(222222222222222222);
        let third = UserId::new(333333333333333333);

        add_points(&pool, guild, top, 5).await.expect("add points");
        add_points(&pool, guild, second, 20)
            .await
            .expect("add points");
        add_points(&pool, guild, third, 12)
            .await
            .expect("add points");
        add_points(&pool, other, top, 40)
            .await
            .expect("add points in another server");

        assert_eq!(
            leaderboard(&pool, guild, 10)
                .await
                .expect("read the leaderboard"),
            vec![(second, 20_i64), (third, 12_i64), (top, 5_i64)],
            "the most points first, and only this server's points"
        );

        assert_eq!(
            leaderboard(&pool, guild, 2)
                .await
                .expect("read the leaderboard"),
            vec![(second, 20_i64), (third, 12_i64)],
            "only as many as were asked for"
        );
        assert!(
            leaderboard(&pool, GuildId::new(4), 10)
                .await
                .expect("read the leaderboard")
                .is_empty(),
            "a server with no game played has an empty leaderboard"
        );
    }

    /// A live stream has no length, so it is listened to for no counted seconds.
    #[test]
    fn the_seconds_of_a_song_are_its_duration_rounded() {
        assert_eq!(played_secs(Some(200.4)), 200);
        assert_eq!(played_secs(Some(200.6)), 201);
        assert_eq!(played_secs(Some(0.0)), 0);
        assert_eq!(played_secs(Some(-5.0)), 0);
        assert_eq!(played_secs(None), 0, "a live stream has no length");
    }
}
