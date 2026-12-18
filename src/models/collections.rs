//! Saved playlists (Jockie group D): playlists a person keeps, in the database.
//!
//! A playlist is a name and a list of songs, held per person. Every change is one
//! transaction, so a half-written playlist never appears, and the name of a playlist is
//! compared case-insensitively (`name` in the schema is `COLLATE NOCASE`).

use crate::db::bitcast;
use serenity::all::UserId;
use sqlx::Row;
use sqlx::sqlite::SqlitePool;

/// How many playlists one person may keep.
pub const MAX_COLLECTIONS: i64 = 50;

/// How many songs one playlist may hold.
pub const MAX_SONGS: i64 = 1000;

/// The longest a playlist name may be, counted in characters.
pub const MAX_NAME: usize = 50;

const FIND_BY_NAME: &str = "SELECT id FROM collections WHERE owner = ? AND name = ? COLLATE NOCASE";
const NEW_COLLECTION: &str = "INSERT INTO collections (owner, name) VALUES (?, ?)";
const NEW_SONG: &str = "INSERT INTO collection_songs (collection_id, pos, url, title, duration) VALUES (?, ?, ?, ?, ?)";
const SONGS_OF: &str = concat!(
    "SELECT song.url, song.title, song.duration FROM collection_songs AS song ",
    "JOIN collections AS collection ON collection.id = song.collection_id ",
    "WHERE collection.owner = ? AND collection.name = ? COLLATE NOCASE ORDER BY song.pos",
);

/// One saved song. A live stream is a song like any other, with no length.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedSong {
    pub url: String,
    pub title: Option<String>,
    pub duration: Option<f64>,
}

#[derive(Debug, thiserror::Error)]
pub enum CollectionError {
    /// The name was empty or longer than [`MAX_NAME`].
    #[error("a playlist name is 1 to {MAX_NAME} characters")]
    BadName,

    /// The person already keeps [`MAX_COLLECTIONS`] playlists.
    #[error("a person keeps at most {MAX_COLLECTIONS} playlists")]
    TooManyCollections { limit: i64 },

    /// The playlist already holds [`MAX_SONGS`] songs.
    #[error("a playlist holds at most {MAX_SONGS} songs")]
    TooManySongs { limit: i64 },

    /// Another of that person's playlists is already named that.
    #[error("a playlist named `{name}` already exists")]
    NameTaken { name: String },

    /// That person has no playlist named that.
    #[error("no playlist named `{name}`")]
    MissingCollection { name: String },

    #[error("database: {0}")]
    Sqlx(#[from] sqlx::Error),
}

/// The name a command was given, trimmed, or [`CollectionError::BadName`].
fn checked_name(name: &str) -> Result<&str, CollectionError> {
    let name = name.trim();

    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(CollectionError::BadName);
    }

    Ok(name)
}

/// The id of one of `owner`'s playlists by name, whatever the case of the name.
///
/// Runnable on the pool or inside a transaction, so a change reads and writes on the
/// same connection.
async fn id_of<'c, E>(exec: E, owner: UserId, name: &str) -> Result<Option<i64>, sqlx::Error>
where
    E: sqlx::Executor<'c, Database = sqlx::Sqlite>,
{
    sqlx::query_as::<_, (i64,)>(FIND_BY_NAME)
        .bind(bitcast(owner.get()))
        .bind(name)
        .fetch_optional(exec)
        .await
        .map(|row| row.map(|row| row.0))
}

/// Write `songs` into `owner`'s playlist named `name`, replacing whatever that name
/// already held. One transaction, so the playlist is never left half written.
pub async fn save(
    pool: &SqlitePool,
    owner: UserId,
    name: &str,
    songs: &[SavedSong],
) -> Result<(), CollectionError> {
    let name = checked_name(name)?;

    if songs.len() as i64 > MAX_SONGS {
        return Err(CollectionError::TooManySongs { limit: MAX_SONGS });
    }

    let mut tx = pool.begin().await?;

    let id = match id_of(&mut *tx, owner, name).await? {
        Some(id) => {
            sqlx::query("DELETE FROM collection_songs WHERE collection_id = ?")
                .bind(id)
                .execute(&mut *tx)
                .await?;
            id
        }
        None => {
            let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM collections WHERE owner = ?")
                .bind(bitcast(owner.get()))
                .fetch_one(&mut *tx)
                .await?;

            if count.0 >= MAX_COLLECTIONS {
                return Err(CollectionError::TooManyCollections {
                    limit: MAX_COLLECTIONS,
                });
            }

            sqlx::query(NEW_COLLECTION)
                .bind(bitcast(owner.get()))
                .bind(name)
                .execute(&mut *tx)
                .await?
                .last_insert_rowid()
        }
    };

    for (pos, song) in songs.iter().enumerate() {
        sqlx::query(NEW_SONG)
            .bind(id)
            .bind(pos as i64)
            .bind(&song.url)
            .bind(song.title.as_deref())
            .bind(song.duration)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Add one song to the end of `owner`'s playlist named `name`.
pub async fn add(
    pool: &SqlitePool,
    owner: UserId,
    name: &str,
    song: SavedSong,
) -> Result<(), CollectionError> {
    let name = checked_name(name)?;

    let mut tx = pool.begin().await?;

    let id = id_of(&mut *tx, owner, name)
        .await?
        .ok_or(CollectionError::MissingCollection {
            name: name.to_owned(),
        })?;

    // The positions of a playlist are 0..n-1, so the next free one is the highest plus one.
    let pos: (i64,) = sqlx::query_as(
        "SELECT COALESCE(MAX(pos), -1) + 1 FROM collection_songs WHERE collection_id = ?",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;

    if pos.0 >= MAX_SONGS {
        return Err(CollectionError::TooManySongs { limit: MAX_SONGS });
    }

    sqlx::query(NEW_SONG)
        .bind(id)
        .bind(pos.0)
        .bind(&song.url)
        .bind(song.title.as_deref())
        .bind(song.duration)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

/// Read one of `owner`'s playlists back, in order. `None` when that name was never
/// saved; an empty list when it was saved with nothing in it.
pub async fn load(
    pool: &SqlitePool,
    owner: UserId,
    name: &str,
) -> Result<Option<Vec<SavedSong>>, CollectionError> {
    let name = checked_name(name)?;

    if id_of(pool, owner, name).await?.is_none() {
        return Ok(None);
    }

    let rows = sqlx::query(SONGS_OF)
        .bind(bitcast(owner.get()))
        .bind(name)
        .fetch_all(pool)
        .await?;

    let songs = rows
        .into_iter()
        .map(|row| {
            Ok(SavedSong {
                url: row.try_get::<String, _>("url")?,
                title: row.try_get::<Option<String>, _>("title")?,
                duration: row.try_get::<Option<f64>, _>("duration")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;

    Ok(Some(songs))
}

/// Every playlist of `owner`, by name, each with how many songs it holds.
pub async fn list(pool: &SqlitePool, owner: UserId) -> Result<Vec<(String, i64)>, CollectionError> {
    let rows = sqlx::query(concat!(
        "SELECT collection.name AS name, COUNT(song.pos) AS songs ",
        "FROM collections AS collection ",
        "LEFT JOIN collection_songs AS song ON song.collection_id = collection.id ",
        "WHERE collection.owner = ? ",
        "GROUP BY collection.id ORDER BY collection.name COLLATE NOCASE",
    ))
    .bind(bitcast(owner.get()))
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("name")?,
                row.try_get::<i64, _>("songs")?,
            ))
        })
        .collect()
}

/// Delete one of `owner`'s playlists, and with it its songs. Returns whether a playlist
/// was there.
pub async fn delete(pool: &SqlitePool, owner: UserId, name: &str) -> Result<bool, CollectionError> {
    let name = checked_name(name)?;

    let mut tx = pool.begin().await?;

    let Some(id) = id_of(&mut *tx, owner, name).await? else {
        return Ok(false);
    };

    // `collection_songs` cascades on the collection, which needs `foreign_keys = ON`;
    // [`crate::db::open`] turns it on for every connection.
    sqlx::query("DELETE FROM collections WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(true)
}

/// Rename one of `owner`'s playlists. Refused when the name is taken, whatever its
/// case, and when the old name is not there.
pub async fn rename(
    pool: &SqlitePool,
    owner: UserId,
    from: &str,
    to: &str,
) -> Result<(), CollectionError> {
    let from = checked_name(from)?;
    let to = checked_name(to)?;

    let mut tx = pool.begin().await?;

    let Some(id) = id_of(&mut *tx, owner, from).await? else {
        return Err(CollectionError::MissingCollection {
            name: from.to_owned(),
        });
    };

    // The name a clash is reported by: renaming onto the collection's own name is a
    // clash like any other, so nothing is rewritten.
    if id_of(&mut *tx, owner, to).await?.is_some() {
        return Err(CollectionError::NameTaken {
            name: to.to_owned(),
        });
    }

    sqlx::query("UPDATE collections SET name = ? WHERE id = ?")
        .bind(to)
        .bind(id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{CollectionError, SavedSong, add, delete, list, load, rename, save};
    use serenity::all::UserId;
    use sqlx::sqlite::SqlitePool;

    /// Every test gets its own database, like [`crate::db`]'s tests.
    async fn db() -> SqlitePool {
        crate::db::open("sqlite::memory:")
            .await
            .expect("an in-memory database must open")
    }

    fn song(index: usize) -> SavedSong {
        SavedSong {
            url: format!("https://youtu.be/{index}"),
            title: Some(format!("Bài {index}")),
            duration: Some(index as f64 * 30.0),
        }
    }

    /// Saving writes the songs in order, and loading brings them back in that order,
    /// with what was known about each of them.
    #[tokio::test]
    async fn saving_then_loading_keeps_the_order_of_the_songs() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        let songs = vec![song(0), song(1), song(2)];
        save(&pool, owner, "nhac tre", &songs)
            .await
            .expect("save a playlist");

        let loaded = load(&pool, owner, "nhac tre")
            .await
            .expect("load")
            .expect("the playlist must exist");

        assert_eq!(loaded, songs, "the order and every field must come back");
    }

    /// Saving again replaces the playlist: the old songs are gone, the new ones are
    /// there, and the collection is still one.
    #[tokio::test]
    async fn saving_a_name_that_is_taken_replaces_it() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        save(&pool, owner, "vpop", &[song(0), song(1)])
            .await
            .expect("save");
        save(&pool, owner, "VPOP", &[song(2)])
            .await
            .expect("save the same name again");

        assert_eq!(
            list(&pool, owner).await.expect("list"),
            vec![("vpop".to_owned(), 1_i64)],
            "one collection, with the new songs only, and the name it was first saved under"
        );
    }

    /// A person keeps at most 50 playlists; a name already theirs is not a new one.
    #[tokio::test]
    async fn a_person_keeps_at_most_fifty_collections() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        for index in 0..50 {
            save(&pool, owner, &format!("pl {index}"), &[song(index)])
                .await
                .expect("save a playlist");
        }

        // Replacing a name that is already there is not a new collection.
        save(&pool, owner, "pl 0", &[song(99)])
            .await
            .expect("save over an existing name");

        let error = save(&pool, owner, "pl 50", &[song(50)])
            .await
            .expect_err("the 51st is refused");
        assert!(
            matches!(error, CollectionError::TooManyCollections { limit: 50 }),
            "the limit is reported: {error:?}"
        );

        // The limit is per person.
        save(&pool, UserId::new(222222222222222222), "pl 50", &[song(50)])
            .await
            .expect("another person may keep one");
    }

    /// One playlist holds at most 1000 songs.
    #[tokio::test]
    async fn a_playlist_holds_at_most_a_thousand_songs() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        let full: Vec<SavedSong> = (0..1000).map(song).collect();
        save(&pool, owner, "full", &full)
            .await
            .expect("a full playlist is allowed");

        let error = save(
            &pool,
            owner,
            "over",
            &(0..1001).map(song).collect::<Vec<_>>(),
        )
        .await
        .expect_err("more than 1000 songs is refused");
        assert!(
            matches!(error, CollectionError::TooManySongs { limit: 1000 }),
            "the limit is reported: {error:?}"
        );

        let error = add(&pool, owner, "full", song(1000))
            .await
            .expect_err("a full playlist takes nothing more");
        assert!(
            matches!(error, CollectionError::TooManySongs { limit: 1000 }),
            "the limit is reported: {error:?}"
        );

        assert_eq!(
            load(&pool, owner, "full")
                .await
                .expect("load")
                .expect("it exists")
                .len(),
            1000,
            "the refused song was not written"
        );
    }

    /// `add` puts the song at the end of the playlist, after what is already there.
    #[tokio::test]
    async fn adding_puts_a_song_at_the_end() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        save(&pool, owner, "vpop", &[song(0)]).await.expect("save");

        add(&pool, owner, "vpop", song(1)).await.expect("add");

        assert_eq!(
            load(&pool, owner, "vpop").await.expect("load"),
            Some(vec![song(0), song(1)])
        );
    }

    /// A name must be 1 to 50 characters, whatever the command it was typed into.
    #[tokio::test]
    async fn a_name_must_be_between_one_and_fifty_characters() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        for name in ["", "   ", &"x".repeat(51)] {
            let error = save(&pool, owner, name, &[song(0)])
                .await
                .expect_err("that is not a name");
            assert!(
                matches!(error, CollectionError::BadName),
                "{name:?}: {error:?}"
            );
        }

        // Fifty characters is a name, and it is the characters that count, not the bytes.
        let name = "â".repeat(50);
        save(&pool, owner, &name, &[song(0)])
            .await
            .expect("fifty characters is a name");

        assert!(matches!(
            add(&pool, owner, "", song(0)).await,
            Err(CollectionError::BadName)
        ));
        assert!(matches!(
            rename(&pool, owner, "â", "").await,
            Err(CollectionError::BadName)
        ));
    }

    /// Renaming onto a name the person already has fails, whatever the case, and the
    /// old name keeps its songs when the rename is refused.
    #[tokio::test]
    async fn renaming_onto_a_taken_name_fails() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        save(&pool, owner, "vpop", &[song(0), song(1)])
            .await
            .expect("save");
        save(&pool, owner, "ballad", &[song(2)])
            .await
            .expect("save");

        assert!(matches!(
            rename(&pool, owner, "vpop", "BALLAD").await,
            Err(CollectionError::NameTaken { .. })
        ));
        assert!(matches!(
            rename(&pool, owner, "vpop", "vpop").await,
            Err(CollectionError::NameTaken { .. })
        ));

        assert_eq!(
            list(&pool, owner).await.expect("list"),
            vec![("ballad".to_owned(), 1_i64), ("vpop".to_owned(), 2_i64)],
            "both names are still there, with their songs"
        );

        assert!(matches!(
            rename(&pool, owner, "nope", "whatever").await,
            Err(CollectionError::MissingCollection { .. })
        ));
    }

    /// A rename keeps the songs, in order, under the new name.
    #[tokio::test]
    async fn renaming_keeps_the_songs() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        save(&pool, owner, "vpop", &[song(0), song(1)])
            .await
            .expect("save");

        rename(&pool, owner, "VPOP", "nhac tre")
            .await
            .expect("rename");

        assert_eq!(
            load(&pool, owner, "nhac tre").await.expect("load"),
            Some(vec![song(0), song(1)])
        );
        assert!(
            load(&pool, owner, "vpop").await.expect("load").is_none(),
            "the old name is gone"
        );
    }

    /// Deleting a collection takes its songs with it.
    #[tokio::test]
    async fn deleting_a_collection_takes_its_songs() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        save(&pool, owner, "vpop", &[song(0), song(1)])
            .await
            .expect("save");

        assert!(
            delete(&pool, owner, "VPOP").await.expect("delete"),
            "the saved name is deleted, whatever its case"
        );

        let rows: Vec<(i64,)> = sqlx::query_as("SELECT collection_id FROM collection_songs")
            .fetch_all(&pool)
            .await
            .expect("read the songs");
        assert!(
            rows.is_empty(),
            "every song went with the collection: {rows:?}"
        );

        assert!(
            !delete(&pool, owner, "vpop").await.expect("delete again"),
            "a name that is not there is reported"
        );
    }

    /// `list` gives a person's playlists with how many songs each holds, by name, and
    /// only theirs.
    #[tokio::test]
    async fn listing_shows_every_playlist_of_one_person() {
        let pool = db().await;
        let one = UserId::new(111111111111111111);
        let two = UserId::new(222222222222222222);

        save(&pool, one, "vpop", &[song(0), song(1)])
            .await
            .expect("save");
        save(&pool, one, "ballad", &[song(2)]).await.expect("save");
        save(&pool, two, "vpop", &[song(3)]).await.expect("save");

        assert_eq!(
            list(&pool, one).await.expect("list"),
            vec![("ballad".to_owned(), 1_i64), ("vpop".to_owned(), 2_i64)]
        );
        assert_eq!(
            list(&pool, two).await.expect("list"),
            vec![("vpop".to_owned(), 1_i64)]
        );
        assert!(list(&pool, UserId::new(3)).await.expect("list").is_empty());
    }

    /// Loading a playlist nobody saved answers `None`, so the command can say so; a
    /// playlist that exists but is empty answers an empty list.
    #[tokio::test]
    async fn loading_a_missing_playlist_is_reported() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        assert!(load(&pool, owner, "vpop").await.expect("load").is_none());

        save(&pool, owner, "vpop", &[])
            .await
            .expect("save an empty playlist");

        assert_eq!(
            load(&pool, owner, "vpop").await.expect("load"),
            Some(vec![]),
            "the playlist is there, with nothing in it"
        );
    }

    /// A live stream has no length: it is saved as a song whose duration is unknown.
    #[tokio::test]
    async fn a_live_song_is_saved_without_a_length() {
        let pool = db().await;
        let owner = UserId::new(111111111111111111);

        let live = SavedSong {
            url: "https://www.youtube.com/@LofiGirl/live".to_owned(),
            title: Some("lofi girl".to_owned()),
            duration: None,
        };

        save(&pool, owner, "live", &[live.clone(), song(0)])
            .await
            .expect("save");

        assert_eq!(
            load(&pool, owner, "live").await.expect("load"),
            Some(vec![live, song(0)])
        );
    }
}
