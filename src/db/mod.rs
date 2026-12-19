//! SQLite storage. One file beside the bot (`shiba.db`), tables built by the embedded
//! migrations in `migrations/`, no server to run.
//!
//! turto's per-server state stays in an in-memory map for instant reads; every command
//! that changes it writes that server's row straight away with [`persist`], and every
//! row once more on shutdown with [`save_all`]. A crash costs nothing. Live player state
//! stays in memory only.

use crate::models::guild::data::GuildData;
use crate::models::{data::Data, guild::Guilds};
use chrono::Utc;
use serenity::all::GuildId;
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use sqlx::{Executor, Row};
use std::collections::BTreeMap;
use std::path::Path;
use tracing::error;

/// One row per server, written on every change and once on shutdown.
const UPSERT_GUILD: &str = concat!(
    "INSERT INTO guild_state (guild_id, data, updated_at) VALUES (?, ?, ?) ",
    "ON CONFLICT (guild_id) DO UPDATE SET data = excluded.data, updated_at = excluded.updated_at",
);

/// Open a database and bring it up to date: `journal_mode = WAL`, which leaves the file
/// readable while it is written, and `foreign_keys` on, which SQLite leaves off by default
/// and `collection_songs`' cascade needs.
///
/// No compile-time query macros are used anywhere, so no database has to exist (or be
/// reachable) to build.
pub async fn open(url: &str) -> Result<SqlitePool, sqlx::Error> {
    let pool = SqlitePoolOptions::new()
        // One connection: SQLite is a single file, every write here is one row, and one
        // writer can never meet a `SQLITE_BUSY` lock or reorder two writes.
        .max_connections(1)
        // A pragma is per connection, so it has to run for every one the pool hands out.
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                conn.execute("PRAGMA journal_mode = WAL").await?;
                conn.execute("PRAGMA foreign_keys = ON").await?;
                Ok(())
            })
        })
        .connect(url)
        .await?;

    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}

/// Write every server's row, in one transaction. Called on shutdown, when the map is
/// already complete; returns how many servers were written.
pub async fn save_all(pool: &SqlitePool, guilds: &Guilds) -> Result<usize, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let now = Utc::now().timestamp();
    let mut written = 0;

    // Encode first, so no map guard is held across the awaits below.
    let rows = guilds
        .iter()
        .map(|entry| Ok((bitcast(entry.key().get()), encode(entry.value())?)))
        .collect::<Result<Vec<_>, sqlx::Error>>()?;

    for (guild_id, encoded) in rows {
        sqlx::query(UPSERT_GUILD)
            .bind(guild_id)
            .bind(encoded)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        written += 1;
    }

    tx.commit().await?;
    Ok(written)
}

/// Read every server's row back, for a restart. A row that no longer deserializes fails
/// the whole load rather than losing one server silently.
pub async fn load_all(
    pool: &SqlitePool,
) -> Result<dashmap::DashMap<GuildId, GuildData>, sqlx::Error> {
    let rows = sqlx::query("SELECT guild_id, data FROM guild_state")
        .fetch_all(pool)
        .await?;

    let map = dashmap::DashMap::with_capacity(rows.len());
    for row in rows {
        let id = row.try_get::<i64, _>("guild_id")?;
        let stored = row.try_get::<String, _>("data")?;
        let data: GuildData =
            serde_json::from_str(&stored).map_err(|err| sqlx::Error::Decode(err.into()))?;
        map.insert(GuildId::new(uncast(id)), data);
    }

    Ok(map)
}

/// Write one server's row. Called right after a command or a playback step changes that
/// server's data.
pub async fn save_one(
    pool: &SqlitePool,
    guilds: &Guilds,
    guild: GuildId,
) -> Result<(), sqlx::Error> {
    // Encode under the map's read lock, then drop it before awaiting the database: a
    // DashMap guard held across an await blocks every writer of that shard meanwhile.
    let encoded = match guilds.get(&guild) {
        Some(entry) => encode(entry.value())?,
        // Nothing to store yet: the map only holds a server once something happened there.
        None => return Ok(()),
    };

    sqlx::query(UPSERT_GUILD)
        .bind(bitcast(guild.get()))
        .bind(encoded)
        .bind(Utc::now().timestamp())
        .execute(pool)
        .await?;

    Ok(())
}

/// [`save_one`] for a command: logs and swallows a failure, so a command never fails on
/// the database and a lost write is still covered by the shutdown write.
pub async fn persist(data: &Data, guild: GuildId) {
    persist_pool(&data.db, &data.guilds, guild).await;
}

/// The same, for the autonomous playback steps that hold a [`PlayContext`](crate::player)
/// rather than a command [`Data`](crate::models::data::Data).
pub async fn persist_pool(pool: &SqlitePool, guilds: &Guilds, guild: GuildId) {
    if let Err(err) = save_one(pool, guilds, guild).await {
        error!(error = ?err, guild = %guild, "failed to store guild data");
    }
}

/// Import a `guilds.json` written before SQLite, once, into an empty database. Returns
/// whether anything was imported. The file is renamed to `<name>.imported` after the
/// commit, so a second start never imports it again.
pub async fn import_json_once(pool: &SqlitePool, path: &Path) -> Result<bool, ImportError> {
    if !path.is_file() {
        return Ok(false);
    }

    let existing: Option<(i64,)> = sqlx::query_as("SELECT guild_id FROM guild_state LIMIT 1")
        .fetch_optional(pool)
        .await?;
    if existing.is_some() {
        return Ok(false);
    }

    // A stored volume outside `0.0..=1.0` is clamped by the loader rather than failing; a
    // file that cannot be parsed at all is the caller's warning, and the file keeps its name.
    let guilds = Guilds::load(path)?;

    let mut tx = pool.begin().await?;
    let now = Utc::now().timestamp();
    for entry in guilds.iter() {
        sqlx::query(UPSERT_GUILD)
            .bind(bitcast(entry.key().get()))
            .bind(encode(entry.value())?)
            .bind(now)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    let imported = imported_path(path);
    std::fs::rename(path, &imported)?;

    Ok(true)
}

/// The genres of one server, for `/guess start <name>`.
const UPSERT_GENRE: &str = concat!(
    "INSERT INTO guess_genres (guild_id, name, source) VALUES (?, ?, ?) ",
    "ON CONFLICT (guild_id, name) DO UPDATE SET source = excluded.source",
);

/// Save what `/guess genre add` was given for one server, replacing a name already there.
pub async fn add_genre(
    pool: &SqlitePool,
    guild: GuildId,
    name: &str,
    source: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(UPSERT_GENRE)
        .bind(bitcast(guild.get()))
        .bind(name)
        .bind(source)
        .execute(pool)
        .await?;

    Ok(())
}

/// Drop one of a server's genres. Returns whether one was there.
pub async fn remove_genre(
    pool: &SqlitePool,
    guild: GuildId,
    name: &str,
) -> Result<bool, sqlx::Error> {
    let removed = sqlx::query("DELETE FROM guess_genres WHERE guild_id = ? AND name = ?")
        .bind(bitcast(guild.get()))
        .bind(name)
        .execute(pool)
        .await?;

    Ok(removed.rows_affected() > 0)
}

/// Every genre of one server, by name, for [`crate::game::source::resolve_source`].
pub async fn genres(
    pool: &SqlitePool,
    guild: GuildId,
) -> Result<BTreeMap<String, String>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT name, source FROM guess_genres WHERE guild_id = ? ORDER BY name COLLATE NOCASE",
    )
    .bind(bitcast(guild.get()))
    .fetch_all(pool)
    .await?;

    rows.into_iter()
        .map(|row| {
            Ok((
                row.try_get::<String, _>("name")?,
                row.try_get::<String, _>("source")?,
            ))
        })
        .collect()
}

/// `<name>.imported` beside the original file, the name the spec fixes.
fn imported_path(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".imported");
    std::path::PathBuf::from(name)
}

/// A Discord id is a `u64` and the column is a signed integer: keep the bits, not the
/// value, so an id above `i64::MAX` round-trips.
pub(crate) fn bitcast(id: u64) -> i64 {
    id as i64
}

pub(crate) fn uncast(id: i64) -> u64 {
    id as u64
}

fn encode(data: &GuildData) -> Result<String, sqlx::Error> {
    serde_json::to_string(data).map_err(|err| sqlx::Error::Encode(err.into()))
}

#[derive(thiserror::Error, Debug)]
pub enum ImportError {
    #[error("guilds file could not be read: {0}")]
    Io(#[from] std::io::Error),

    #[error("database could not be written: {0}")]
    Sqlx(#[from] sqlx::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::autoleave::AutoleaveType;
    use crate::models::guild::config::GuildConfig;
    use crate::models::guild::repeat::RepeatMode;
    use crate::models::guild::volume::GuildVolume;
    use crate::models::playlist::Playlist;
    use crate::ytdl::YouTubeDl;
    use serenity::all::UserId;
    use std::collections::{HashSet, VecDeque};

    /// Every test gets its own database: an in-memory one lives and dies with the pool.
    async fn db() -> SqlitePool {
        open("sqlite::memory:")
            .await
            .expect("an in-memory database must open")
    }

    fn guild_data() -> GuildData {
        GuildData {
            config: GuildConfig {
                auto_leave: AutoleaveType::On,
                repeat: RepeatMode::Song,
                autoplay: false,
                volume: GuildVolume::try_from(0.42_f32).expect("a volume in range"),
                banned: HashSet::from([UserId::new(111111111111111111)]),
            },
            playlist: Playlist::from(vec![YouTubeDl::new("https://youtu.be/queued")]),
            // The history is session-only, so it is not part of what a round-trip has to
            // bring back.
            history: VecDeque::new(),
            // The effects are session-only too: they are what this run listens with.
            filters: crate::player::filters::Filters::default(),
        }
    }

    /// A Discord id is a `u64` and the column is signed: the bits, not the value, are
    /// what has to survive, so an id above `i64::MAX` round-trips.
    #[test]
    fn an_id_above_i64_max_survives_the_bit_cast() {
        let id = 9_999_999_999_999_999_999_u64;
        assert_eq!(uncast(bitcast(id)), id);
    }

    /// [`open`] applies the migrations; every table the later tasks write to must exist.
    #[tokio::test]
    async fn the_migrations_build_every_table() {
        let pool = db().await;

        let tables: Vec<(String,)> =
            sqlx::query_as("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .fetch_all(&pool)
                .await
                .expect("the migration ledger must be readable");

        let names: Vec<&str> = tables.iter().map(|row| row.0.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "_sqlx_migrations", // sqlx's own ledger
                "collection_songs",
                "collections",
                "guess_genres",
                "guess_points",
                "guild_state",
                "plays",
            ],
            "every table of the schema must exist, and nothing else"
        );

        // The history is read per server by time, so the index has to be there.
        let indexes: Vec<(String,)> = sqlx::query_as(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all(&pool)
        .await
        .expect("the index list must be readable");
        assert_eq!(
            indexes.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
            vec!["plays_guild_at"]
        );
    }

    /// A restart comes back from `guild_state`: everything a server had -- queue, bans,
    /// settings -- must be there.
    #[tokio::test]
    async fn saving_then_loading_round_trips_a_server() {
        let pool = db().await;
        let id = GuildId::new(123456789012345678);

        let guilds = Guilds::default();
        guilds.insert(id, guild_data());

        assert_eq!(
            save_all(&pool, &guilds).await.expect("save"),
            1,
            "one server was written"
        );

        let loaded = Guilds::load_db(&pool).await.expect("load");
        let entry = loaded
            .get(&id)
            .expect("the server must survive a save and a load");

        assert_eq!(
            entry.config.repeat,
            RepeatMode::Song,
            "the settings must survive"
        );
        assert_eq!(*entry.config.volume, 0.42, "the volume must survive");
        assert_eq!(
            entry.config.banned,
            HashSet::from([UserId::new(111111111111111111)]),
            "the ban list must survive"
        );

        let tracks: Vec<YouTubeDl> = entry.playlist.iter().cloned().collect();
        assert_eq!(tracks.len(), 1, "the queue must survive");
        assert_eq!(
            tracks[0].url(),
            "https://youtu.be/queued",
            "the queued song must survive"
        );
        assert_eq!(tracks[0].requester(), None);
    }

    /// The write a command makes right after its change covers that server only.
    #[tokio::test]
    async fn a_single_write_covers_only_the_server_it_was_given() {
        let pool = db().await;
        let written = GuildId::new(111111111111111111);
        let other = GuildId::new(222222222222222222);

        let guilds = Guilds::default();
        guilds.insert(written, guild_data());
        guilds.insert(other, guild_data());

        save_one(&pool, &guilds, written)
            .await
            .expect("write one server");

        let rows: Vec<(i64,)> = sqlx::query_as("SELECT guild_id FROM guild_state")
            .fetch_all(&pool)
            .await
            .expect("read the rows");
        assert_eq!(
            rows,
            vec![(bitcast(written.get()),)],
            "only one server was written"
        );
    }

    /// The import runs once on a database that is still empty and renames the file, so a
    /// second start reads the database and never imports again.
    #[tokio::test]
    async fn an_import_runs_once_and_renames_the_file() {
        let pool = db().await;

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("guilds.json");
        std::fs::write(
            &path,
            r#"{"123456789012345678": {"config": {"auto_leave":"On","repeat":false,"volume":0.5,"banned":[]},"playlist": []}}"#,
        )
        .expect("write fixture");

        assert!(
            import_json_once(&pool, &path).await.expect("import"),
            "an empty database with a file must import it"
        );
        assert_eq!(
            Guilds::load_db(&pool).await.expect("load").len(),
            1,
            "the imported server must be in the database"
        );
        assert!(
            dir.path().join("guilds.json.imported").is_file(),
            "the file must be renamed after the commit"
        );
        assert!(!path.exists(), "the original name must be free");

        // A file left behind by a later hand-edit, on a database that already has data.
        std::fs::write(&path, "{}").expect("write another file");
        assert!(
            !import_json_once(&pool, &path).await.expect("second import"),
            "a database that already holds servers is left alone"
        );
        assert!(path.exists(), "the second file must not be touched");
    }

    /// Genres belong to the server that saved them and to a name of it, so a game can
    /// resolve `>guess start vpop` later. Saving a name twice replaces its source.
    #[tokio::test]
    async fn genres_are_saved_per_server_and_a_name_is_replaced() {
        let pool = db().await;
        let one = GuildId::new(111111111111111111);
        let two = GuildId::new(222222222222222222);

        add_genre(
            &pool,
            one,
            "vpop",
            "https://www.youtube.com/playlist?list=PLx",
        )
        .await
        .expect("save a genre");
        add_genre(&pool, one, "VPOP", "nhac tre viet nam")
            .await
            .expect("save the same name again");
        add_genre(&pool, two, "ballad", "ballad viet nam")
            .await
            .expect("save a genre in another server");

        assert_eq!(
            genres(&pool, one).await.expect("read the genres"),
            BTreeMap::from([("vpop".to_owned(), "nhac tre viet nam".to_owned())]),
            "a name of the same server is replaced, whatever its case, and keeps the spelling it was first saved with"
        );
        assert_eq!(
            genres(&pool, two).await.expect("read the genres"),
            BTreeMap::from([("ballad".to_owned(), "ballad viet nam".to_owned())]),
            "another server keeps its own genres"
        );
    }

    /// `>guess genre remove` reports whether the name was saved at all.
    #[tokio::test]
    async fn a_genre_is_removed_by_name() {
        let pool = db().await;
        let guild = GuildId::new(111111111111111111);

        add_genre(&pool, guild, "vpop", "vpop")
            .await
            .expect("save a genre");

        assert!(
            remove_genre(&pool, guild, "vpop").await.expect("remove"),
            "the saved name is removed"
        );
        assert!(
            !remove_genre(&pool, guild, "vpop")
                .await
                .expect("remove again"),
            "a name that is not there is reported"
        );
        assert!(genres(&pool, guild).await.expect("read").is_empty());
    }

    /// `--data` may point at a file that was never written, which is the normal case.
    #[tokio::test]
    async fn an_import_without_a_file_does_nothing() {
        let pool = db().await;
        let dir = tempfile::tempdir().expect("temp dir");

        assert!(
            !import_json_once(&pool, &dir.path().join("missing.json"))
                .await
                .expect("import"),
            "no file means nothing to import"
        );
    }
}
