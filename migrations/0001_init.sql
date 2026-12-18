-- The whole schema, so an empty file beside the bot becomes a working database on the
-- first start. Discord ids are stored as INTEGER, bit-cast from u64, so ids above
-- `i64::MAX` survive too.

-- One JSON row per server: settings, queue, bans. The in-memory map stays the fast
-- read side; this is the copy a restart comes back from.
CREATE TABLE guild_state (
    guild_id INTEGER PRIMARY KEY,
    data TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE collections (
    id INTEGER PRIMARY KEY,
    owner INTEGER NOT NULL,
    name TEXT NOT NULL COLLATE NOCASE,
    UNIQUE (owner, name)
);

-- A collection's songs, in order. `pos` is part of the key so the order is stored,
-- not inferred from insertion order.
CREATE TABLE collection_songs (
    collection_id INTEGER NOT NULL REFERENCES collections (id) ON DELETE CASCADE,
    pos INTEGER NOT NULL,
    url TEXT NOT NULL,
    title TEXT,
    duration REAL,
    PRIMARY KEY (collection_id, pos)
);

-- Every song that started playing, for `>topsongs` and the leaderboard.
CREATE TABLE plays (
    id INTEGER PRIMARY KEY,
    guild_id INTEGER NOT NULL,
    at INTEGER NOT NULL,
    url TEXT NOT NULL,
    title TEXT NOT NULL,
    requester INTEGER,
    secs INTEGER NOT NULL
);

CREATE INDEX plays_guild_at ON plays (guild_id, at);

CREATE TABLE guess_points (
    guild_id INTEGER NOT NULL,
    user_id INTEGER NOT NULL,
    points INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (guild_id, user_id)
);

CREATE TABLE guess_genres (
    guild_id INTEGER NOT NULL,
    name TEXT NOT NULL COLLATE NOCASE,
    source TEXT NOT NULL,
    PRIMARY KEY (guild_id, name)
);