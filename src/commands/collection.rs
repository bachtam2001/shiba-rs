//! Saved playlists: `/collection save|load|list|show|add|delete|rename`, prefix `pl`.
//!
//! A playlist belongs to a person and lives in the database (`collections`,
//! `collection_songs`, built by Task 8b). `save` stores the song that is playing plus the
//! queue, `add` stores only the song that is playing, and `load` appends a playlist to
//! the queue with the person who loaded it as the requester -- anyone may load someone
//! else's, by naming them.
//!
//! A song is stored as a link, a title and a length, which is all the table has: a live
//! stream is saved like any other song, so it comes back as a link with no length rather
//! than as the stream it was.

use crate::{
    models::{
        alias::{Command, Context},
        collections::{self, CollectionError, SavedSong},
        error::CommandError,
    },
    shiba,
    ytdl::{YouTubeDl, YouTubeDlMetadata},
};
use rand::seq::SliceRandom;
use serenity::all::{GuildId, UserId};
use tracing::warn;

/// `>collection` with no subcommand: the ways in, written with the server's own prefix.
fn usage_with(prefix: &str) -> String {
    format!(
        "Playlist đã lưu: `{prefix}collection save <tên>`, `{prefix}collection load <tên> [@người] [shuffle]`, `{prefix}collection list [@người]`, `{prefix}collection show <tên> [@người] [trang]`, `{prefix}collection add <tên>`, `{prefix}collection delete <tên>`, `{prefix}collection rename <cũ> <mới>`"
    )
}

/// Nothing to save: no song is playing and the queue is empty.
const NOTHING_TO_SAVE: &str = "Chưa có bài nào để lưu: đang không phát bài nào và hàng đợi cũng trống <:meow_glance:758735706360774666>";

/// No song is playing, so `/collection add` has nothing to add.
const NOTHING_PLAYING: &str =
    "Đang không phát bài nào, nên chưa có gì để thêm <:pepe_suicide:758735705882361887>";

/// How many saved songs one page lists, so a page stays inside Discord's message limit.
const PAGE_SIZE: usize = 10;

/// A failure of the database.
const STORAGE_FAILED: &str = "Database lỗi rồi, thử lại sau <:pepe_suicide:758735705882361887>";

/// `/collection`, whose subcommands carry the work.
#[poise::command(
    slash_command,
    prefix_command,
    guild_only,
    subcommands(
        "collection_save",
        "collection_load",
        "collection_list",
        "collection_show",
        "collection_add",
        "collection_delete",
        "collection_rename"
    ),
    aliases("pl")
)]
pub async fn collection(ctx: Context<'_>) -> Result<(), CommandError> {
    shiba::say(ctx, &usage_with(&ctx.data().config.shiba.prefix)).await
}

/// Save the song that is playing and the queue as one playlist, replacing that name.
#[poise::command(slash_command, prefix_command, guild_only, rename = "save")]
pub async fn collection_save(
    ctx: Context<'_>,
    #[description = "Tên playlist, từ 1 đến 50 ký tự"] name: String,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Every song's metadata is looked up, so the reply is deferred before the extracts.
    ctx.defer().await?;
    let songs = saved_items(ctx, guild_id).await;

    if songs.is_empty() {
        return shiba::say(ctx, NOTHING_TO_SAVE).await;
    }

    let saved = songs.len();

    match collections::save(&ctx.data().db, ctx.author().id, &name, &songs).await {
        Ok(()) => {
            shiba::say(
                ctx,
                &format!(
                    "Đã lưu **{saved}** bài vào playlist **{name}** <:hutthuoc:779543902617206804>",
                ),
            )
            .await
        }
        Err(error) => {
            warn_on_failure(&error);
            shiba::say(ctx, &reply(&error)).await
        }
    }
}

/// Add the song that is playing to the end of a playlist.
#[poise::command(slash_command, prefix_command, guild_only, rename = "add")]
pub async fn collection_add(
    ctx: Context<'_>,
    #[description = "Tên playlist, từ 1 đến 50 ký tự"] name: String,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    ctx.defer().await?;

    let Some(song) = playing_song(ctx, guild_id).await else {
        return shiba::say(ctx, NOTHING_PLAYING).await;
    };

    let title = label_of(&song);

    match collections::add(&ctx.data().db, ctx.author().id, &name, song).await {
        Ok(()) => {
            shiba::say(
                ctx,
                &format!(
                    "Đã thêm **{title}** vào playlist **{name}** <:hutthuoc:779543902617206804>"
                ),
            )
            .await
        }
        Err(error) => {
            warn_on_failure(&error);
            shiba::say(ctx, &reply(&error)).await
        }
    }
}

/// Append a saved playlist to the queue, by whoever loads it.
#[poise::command(slash_command, prefix_command, guild_only, rename = "load")]
pub async fn collection_load(
    ctx: Context<'_>,
    #[description = "Tên playlist"] name: String,
    #[description = "Playlist của ai, mặc định là của bạn"] owner: Option<UserId>,
    #[description = "Xếp các bài theo thứ tự ngẫu nhiên"] shuffle: Option<bool>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let owner = owner.unwrap_or(ctx.author().id);

    let songs = match collections::load(&ctx.data().db, owner, &name).await {
        Ok(Some(songs)) => songs,
        Ok(None) => {
            return shiba::say(ctx, &reply(&CollectionError::MissingCollection { name })).await;
        }
        Err(error) => {
            warn_on_failure(&error);
            return shiba::say(ctx, &reply(&error)).await;
        }
    };

    if songs.is_empty() {
        return shiba::say(ctx, &empty(&name)).await;
    }

    let queued = songs.len();
    let requester = ctx.author().id;
    let mut tracks: Vec<YouTubeDl> = songs.iter().map(|song| track_of(song, requester)).collect();

    if shuffle.unwrap_or(false) {
        tracks.shuffle(&mut rand::rng());
    }

    // Append, then write that server's row once the map guard is dropped: a DashMap guard
    // held across an await blocks every writer of that shard meanwhile.
    let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
    guild_data.playlist.extend(tracks);
    drop(guild_data);
    crate::db::persist(ctx.data(), guild_id).await;

    shiba::say(
        ctx,
        &format!(
            "Đã xếp **{queued}** bài từ playlist **{name}** vào hàng đợi <:hutthuoc:779543902617206804>"
        ),
    )
    .await
}

/// List one person's playlists, each with how many songs it holds.
#[poise::command(slash_command, prefix_command, guild_only, rename = "list")]
pub async fn collection_list(
    ctx: Context<'_>,
    #[description = "Playlist của ai, mặc định là của bạn"] owner: Option<UserId>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let owner = owner.unwrap_or(ctx.author().id);

    let playlists = match collections::list(&ctx.data().db, owner).await {
        Ok(playlists) => playlists,
        Err(error) => {
            warn_on_failure(&error);
            return shiba::say(ctx, &reply(&error)).await;
        }
    };

    let header = owned_by(ctx, owner == ctx.author().id, owner);

    if playlists.is_empty() {
        let prefix = ctx.data().config.shiba.prefix.as_str();
        return shiba::say(
            ctx,
            &format!("{header}\nChưa lưu playlist nào. Lưu đi: `{prefix}collection save <tên>`"),
        )
        .await;
    }
    let lines: Vec<String> = playlists
        .iter()
        .enumerate()
        .map(|(index, (name, songs))| format!("{}. **{name}** ({songs} bài)", index + 1))
        .collect();

    shiba::say(ctx, &format!("{}\n{}", header, lines.join("\n"))).await
}

/// Show one playlist, ten songs a page.
#[poise::command(slash_command, prefix_command, guild_only, rename = "show")]
pub async fn collection_show(
    ctx: Context<'_>,
    #[description = "Tên playlist"] name: String,
    #[description = "Playlist của ai, mặc định là của bạn"] owner: Option<UserId>,
    #[description = "Trang cần xem, bài thứ nhất nằm ở trang 1"]
    #[min = 1]
    page: Option<usize>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let owner = owner.unwrap_or(ctx.author().id);

    let songs = match collections::load(&ctx.data().db, owner, &name).await {
        Ok(Some(songs)) => songs,
        Ok(None) => {
            return shiba::say(ctx, &reply(&CollectionError::MissingCollection { name })).await;
        }
        Err(error) => {
            warn_on_failure(&error);
            return shiba::say(ctx, &reply(&error)).await;
        }
    };

    if songs.is_empty() {
        return shiba::say(ctx, &empty(&name)).await;
    }

    let total_pages = page_len(songs.len());
    let asked = page.unwrap_or(1);

    if asked > total_pages {
        return shiba::say(
            ctx,
            &format!(
                "Playlist **{name}** chỉ có **{total_pages}** trang <:meow_glance:758735706360774666>"
            ),
        )
        .await;
    }

    shiba::say(ctx, &page_lines(&songs, asked).join("\n")).await
}

/// Drop one of a person's playlists.
#[poise::command(slash_command, prefix_command, guild_only, rename = "delete")]
pub async fn collection_delete(
    ctx: Context<'_>,
    #[description = "Tên playlist"] name: String,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    match collections::delete(&ctx.data().db, ctx.author().id, &name).await {
        Ok(true) => {
            shiba::say(
                ctx,
                &format!("Đã xoá playlist **{name}** <:hutthuoc:779543902617206804>"),
            )
            .await
        }
        Ok(false) => shiba::say(ctx, &reply(&CollectionError::MissingCollection { name })).await,
        Err(error) => {
            warn_on_failure(&error);
            shiba::say(ctx, &reply(&error)).await
        }
    }
}

/// Rename one of a person's playlists.
#[poise::command(slash_command, prefix_command, guild_only, rename = "rename")]
pub async fn collection_rename(
    ctx: Context<'_>,
    #[description = "Tên hiện tại"] from: String,
    #[description = "Tên mới, từ 1 đến 50 ký tự"] to: String,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    match collections::rename(&ctx.data().db, ctx.author().id, &from, &to).await {
        Ok(()) => {
            shiba::say(
                ctx,
                &format!("Đã đổi **{from}** thành **{to}** <:hutthuoc:779543902617206804>"),
            )
            .await
        }
        Err(error) => {
            warn_on_failure(&error);
            shiba::say(ctx, &reply(&error)).await
        }
    }
}

/// How many pages the songs of a playlist take, at [`PAGE_SIZE`] a page.
pub fn page_len(total: usize) -> usize {
    total.div_ceil(PAGE_SIZE)
}

/// One page of a playlist as numbered lines, `page` counted from 1.
pub fn page_lines(songs: &[SavedSong], page: usize) -> Vec<String> {
    let start = page.saturating_sub(1) * PAGE_SIZE;

    songs
        .iter()
        .skip(start)
        .take(PAGE_SIZE)
        .enumerate()
        .map(|(index, song)| format!("{}. {}", start + index + 1, label_of(song)))
        .collect()
}

/// How a saved song is shown: its title, or its link when it has none.
fn label_of(song: &SavedSong) -> String {
    song.title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| song.url.clone())
}

/// A saved song as a queued track: its metadata is already known, so the first display of
/// it needs no extract. The person who loads it asked for it.
fn track_of(song: &SavedSong, requester: UserId) -> YouTubeDl {
    YouTubeDl::new_with(
        song.url.clone(),
        YouTubeDlMetadata {
            artist: None,
            album: None,
            channel: None,
            duration: song.duration,
            filesize: None,
            http_headers: None,
            release_date: None,
            thumbnail: None,
            title: song.title.clone(),
            track: None,
            upload_date: None,
            uploader: None,
            url: song.url.clone(),
            webpage_url: Some(song.url.clone()),
            protocol: None,
            timestamp: None,
            uploader_url: None,
            channel_url: None,
            is_live: None,
            available_at: None,
        },
    )
    .requested_by(requester)
}

/// A saved song from a track, with what its metadata says.
///
/// The link kept is the one that does not expire: a signed googlevideo link dies within
/// hours, while the watch page resolves again whenever it is played. A live stream is
/// saved like any other song, so its `duration` is whatever the metadata knows, which for
/// a stream is nothing.
fn saved_song(item: &YouTubeDl, meta: Option<&YouTubeDlMetadata>) -> SavedSong {
    SavedSong {
        url: meta
            .and_then(|meta| meta.webpage_url.as_deref())
            .filter(|url| !url.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| item.url().to_owned()),
        title: meta
            .and_then(|meta| meta.title.as_deref())
            .or_else(|| item.title())
            .map(str::to_owned),
        duration: meta.and_then(|meta| meta.duration),
    }
}

/// The song that is playing in one server, if there is one.
///
/// The track is cloned out of the `playing` map before its metadata is fetched: that map
/// is shared by every guild, and its read lock must not be held across an await.
async fn playing_song(ctx: Context<'_>, guild_id: GuildId) -> Option<SavedSong> {
    let track = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.ytdlfile.clone())?;

    let meta = track.fetch_metadata().await.ok();

    Some(saved_song(&track, meta.as_deref()))
}

/// The song that is playing, then the queue, each as a saved song.
async fn saved_items(ctx: Context<'_>, guild_id: GuildId) -> Vec<SavedSong> {
    let mut songs = Vec::new();

    if let Some(song) = playing_song(ctx, guild_id).await {
        songs.push(song);
    }

    // The queue is copied out under the map's read lock and the guard goes before the
    // extracts, which take seconds each.
    let queued = ctx
        .data()
        .guilds
        .get(&guild_id)
        .map(|data| data.playlist.iter().cloned().collect::<Vec<_>>());

    if let Some(queued) = queued {
        for track in &queued {
            let meta = track.fetch_metadata().await.ok();
            songs.push(saved_song(track, meta.as_deref()));
        }
    }

    songs
}

/// Whose playlists are being shown: the caller's own, or the person named.
fn owned_by(ctx: Context<'_>, own: bool, owner: UserId) -> String {
    if own {
        return "Playlist của bạn:".to_owned();
    }

    let name = ctx
        .cache()
        .user(owner)
        .map(|user| user.name.clone())
        .unwrap_or_else(|| owner.get().to_string());

    format!("Playlist của **{name}**:")
}

/// The reply for a name that was never saved.
fn empty(name: &str) -> String {
    format!("Playlist **{name}** trống trơn <:pepe_suicide:758735705882361887>")
}

/// What the database answered, in Shiba's words.
fn reply(error: &CollectionError) -> String {
    match error {
        CollectionError::BadName => {
            "Nhập vào đàng hoàng coi, tên playlist từ 1 đến 50 ký tự <:meow_glance:758735706360774666>"
                .to_owned()
        }
        CollectionError::TooManyCollections { limit } => format!(
            "Lưu được tối đa **{limit}** playlist thôi <:pepe_suicide:758735705882361887>"
        ),
        CollectionError::TooManySongs { limit } => format!(
            "Một playlist chỉ chứa được **{limit}** bài <:pepe_suicide:758735705882361887>"
        ),
        CollectionError::NameTaken { name } => format!(
            "Đã có playlist tên **{name}** rồi <:meow_glance:758735706360774666>"
        ),
        CollectionError::MissingCollection { name } => format!(
            "Chưa lưu playlist **{name}** nào <:meow_glance:758735706360774666>"
        ),
        CollectionError::Sqlx(_) => STORAGE_FAILED.to_owned(),
    }
}

/// A failed database write is logged; the reply is what the caller gets.
fn warn_on_failure(error: &CollectionError) {
    if let CollectionError::Sqlx(error) = error {
        warn!(error = ?error, "a saved playlist was not stored");
    }
}

/// The `/collection` command, with a description for the slash registration.
pub fn command() -> Command {
    let mut command = collection();
    command.description = Some("Playlist đã lưu của mỗi người".to_owned());

    for subcommand in command.subcommands.iter_mut() {
        subcommand.description = Some(match subcommand.name.as_str() {
            "save" => "Lưu bài đang phát và hàng đợi thành một playlist".to_owned(),
            "load" => "Xếp một playlist đã lưu vào hàng đợi".to_owned(),
            "list" => "Xem mấy playlist một người đã lưu".to_owned(),
            "show" => "Xem bài trong một playlist, 10 bài một trang".to_owned(),
            "add" => "Thêm bài đang phát vào một playlist".to_owned(),
            "delete" => "Xoá một playlist".to_owned(),
            "rename" => "Đổi tên một playlist".to_owned(),
            _ => subcommand.description.take().unwrap_or_default(),
        });
    }

    command
}

#[cfg(test)]
mod tests {
    use super::{page_len, page_lines, reply, saved_song, track_of, usage_with};
    use crate::models::collections::{CollectionError, SavedSong};
    use crate::ytdl::{YouTubeDl, YouTubeDlMetadata};
    use serenity::all::UserId;

    fn song(index: usize) -> SavedSong {
        SavedSong {
            url: format!("https://youtu.be/{index}"),
            title: Some(format!("Bài {index}")),
            duration: None,
        }
    }

    fn songs(count: usize) -> Vec<SavedSong> {
        (0..count).map(song).collect()
    }

    fn metadata(title: Option<&str>, duration: Option<f64>) -> YouTubeDlMetadata {
        YouTubeDlMetadata {
            artist: None,
            album: None,
            channel: None,
            duration,
            filesize: None,
            http_headers: None,
            release_date: None,
            thumbnail: None,
            title: title.map(str::to_owned),
            track: None,
            upload_date: None,
            uploader: None,
            url: String::new(),
            webpage_url: None,
            protocol: None,
            timestamp: None,
            uploader_url: None,
            channel_url: None,
            is_live: None,
            available_at: None,
        }
    }

    /// The ways in are written with the server's own prefix, never a hardcoded `>`.
    #[test]
    fn the_usage_uses_the_configured_prefix() {
        let usage = usage_with("!");

        assert!(
            !usage.contains(">collection"),
            "no command is written with a hardcoded `>`: {usage}"
        );
        assert!(usage.contains("!collection save"));
        assert!(usage.contains("!collection rename"));
    }

    /// Ten a page, and the last page is the short one.
    #[test]
    fn a_page_holds_ten_songs() {
        assert_eq!(page_len(0), 0);
        assert_eq!(page_len(1), 1);
        assert_eq!(page_len(10), 1);
        assert_eq!(page_len(11), 2);
        assert_eq!(page_len(25), 3);
    }

    /// The first page starts at the first song of the playlist, and the numbers carry on
    /// across the pages.
    #[test]
    fn the_pages_are_numbered_across_the_playlist() {
        let songs = songs(25);

        assert_eq!(page_lines(&songs, 1).len(), 10);
        assert_eq!(page_lines(&songs, 1)[0], "1. Bài 0");
        assert_eq!(page_lines(&songs, 1)[9], "10. Bài 9");

        let last = page_lines(&songs, 3);
        assert_eq!(last.len(), 5, "only five songs are left");
        assert_eq!(last[0], "21. Bài 20");
        assert_eq!(last[4], "25. Bài 24");

        assert!(page_lines(&songs, 4).is_empty(), "a page past the end");
    }

    /// A song with no title is shown by its link, so a page is never blank.
    #[test]
    fn a_song_without_a_title_is_shown_by_its_link() {
        let untitled = SavedSong {
            url: "https://youtu.be/abc".to_owned(),
            title: Some("   ".to_owned()),
            duration: None,
        };

        assert_eq!(page_lines(&[untitled], 1), vec!["1. https://youtu.be/abc"]);
    }

    /// A saved song keeps the link that does not expire and whatever the metadata knows.
    /// A live stream is a song like any other, so it is saved with no length.
    #[test]
    fn a_saved_song_keeps_what_is_known_of_it() {
        let track = YouTubeDl::new("https://youtu.be/live");
        let saved = saved_song(&track, Some(&metadata(Some("Lofi Girl"), None)));

        assert_eq!(
            saved,
            SavedSong {
                url: "https://youtu.be/live".to_owned(),
                title: Some("Lofi Girl".to_owned()),
                duration: None,
            },
            "a live stream has no length"
        );

        let played = YouTubeDl::new("https://youtu.be/vod");
        let mut known = metadata(Some("Bài hát"), Some(212.5));
        known.url = "https://static.googlevideo.com/videoplayback?expire=1".to_owned();
        known.webpage_url = Some("https://www.youtube.com/watch?v=vod".to_owned());

        let saved = saved_song(&played, Some(&known));
        assert_eq!(saved.duration, Some(212.5));
        assert_eq!(
            saved.url, "https://www.youtube.com/watch?v=vod",
            "the watch page is kept, not a signed link that expires"
        );

        // An extract that failed: the song is still saved, by its link.
        let saved = saved_song(&played, None);
        assert_eq!(saved.url, "https://youtu.be/vod");
        assert_eq!(saved.title, None);
        assert_eq!(saved.duration, None);
    }

    /// A loaded song keeps its title and length, and the person who loaded it is the one
    /// who asked for it, so they can skip it without a vote.
    #[test]
    fn a_loaded_song_is_queued_by_the_person_who_loaded_it() {
        let requester = UserId::new(111111111111111111);
        let song = SavedSong {
            url: "https://youtu.be/abc".to_owned(),
            title: Some("Bài hát".to_owned()),
            duration: Some(212.5),
        };

        let track = track_of(&song, requester);

        assert_eq!(track.url(), "https://youtu.be/abc");
        assert_eq!(track.title(), Some("Bài hát"));
        assert_eq!(track.requester(), Some(requester));
    }

    /// Every failure of the database is answered with something to read.
    #[test]
    fn every_failure_is_answered() {
        let errors = [
            CollectionError::BadName,
            CollectionError::TooManyCollections { limit: 50 },
            CollectionError::TooManySongs { limit: 1000 },
            CollectionError::NameTaken {
                name: "vpop".to_owned(),
            },
            CollectionError::MissingCollection {
                name: "vpop".to_owned(),
            },
            CollectionError::Sqlx(sqlx::Error::RowNotFound),
        ];

        for error in errors {
            let reply = reply(&error);
            assert!(!reply.trim().is_empty(), "{error:?} has no reply");
        }

        assert!(
            reply(&CollectionError::NameTaken {
                name: "vpop".to_owned()
            })
            .contains("vpop")
        );
        assert!(reply(&CollectionError::TooManySongs { limit: 1000 }).contains("1000"));
    }

    /// The names of the command and of its subcommands are what the slash registration
    /// and the prefix parser dispatch on, so every one needs a description.
    #[test]
    fn the_command_and_its_subcommands_are_described() {
        let command = super::command();

        assert_eq!(command.name, "collection");
        assert_eq!(command.aliases, vec!["pl".to_owned()]);

        let names: Vec<&str> = command
            .subcommands
            .iter()
            .map(|sub| {
                assert!(
                    sub.description
                        .as_deref()
                        .is_some_and(|desc| !desc.is_empty()),
                    "`{}` has no description",
                    sub.name
                );
                sub.name.as_str()
            })
            .collect();

        assert_eq!(
            names,
            vec!["save", "load", "list", "show", "add", "delete", "rename"]
        );
    }
}
