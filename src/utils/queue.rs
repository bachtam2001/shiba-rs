use super::turto_say;
use crate::{
    message::TurtoMessageKind::{InvalidUrl, NoFfmpeg, Queue},
    models::{
        alias::Context,
        error::CommandError,
        playlist::Playlist,
        queue_item::{QueueItem, QueueItemKind},
    },
    ytdl::{YouTubeDl, YouTubeDlError, live, query::resolve},
};
use std::mem::replace;
use url::Url;

pub enum QueueType {
    Front,
    Back,
}

/// Queue `query`, which is a link or a song name to search for. The reply is deferred
/// before the lookup, since a search takes seconds.
pub async fn enqueue(
    ctx: Context<'_>,
    query: String,
    queue_type: QueueType,
) -> Result<(), CommandError> {
    ctx.defer().await?;

    let parsed = resolve(&query)
        .await
        .map_err(YouTubeDlError::from)?
        .and_then(|url| Url::parse(&url).ok());

    let Some(parsed) = parsed else {
        turto_say(ctx, InvalidUrl(Some(&query))).await?;
        return Ok(());
    };

    let queue_item = QueueItem::new(parsed);

    let Ok(queue_item_kind) = queue_item.query().await else {
        turto_say(ctx, InvalidUrl(Some(&query))).await?;
        return Ok(());
    };

    let title = match queue_item_kind {
        QueueItemKind::Single(playlist_item) => {
            return enqueue_track(ctx, playlist_item, queue_type).await;
        }
        QueueItemKind::Playlist(mut yt_playlist) => {
            let title = yt_playlist.title.take().unwrap_or_default();

            // Every entry of the playlist was asked for by the same person.
            let requester = ctx.author().id;
            let entries = yt_playlist
                .into_iter()
                .map(|item| item.requested_by(requester));

            let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
            let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

            match queue_type {
                QueueType::Front => {
                    let new_playlist = Playlist::from(entries.collect::<Vec<_>>());
                    let tail = replace(&mut guild_data.playlist, new_playlist);
                    guild_data.playlist.extend(tail);
                }
                QueueType::Back => guild_data.playlist.extend(entries),
            }
            drop(guild_data);
            crate::db::persist(ctx.data(), guild_id).await;

            tracing::info!("enqueue playlist success");

            title
        }
    };

    turto_say(ctx, Queue { title: &title }).await?;
    Ok(())
}

/// Queue one track that is already built, asked for by the caller.
pub(crate) async fn enqueue_track(
    ctx: Context<'_>,
    track: YouTubeDl,
    queue_type: QueueType,
) -> Result<(), CommandError> {
    let track = track.requested_by(ctx.author().id);

    let metadata = track.fetch_metadata().await?;

    // A live source is only playable through ffmpeg, so queueing one without it
    // would fail later, with nobody left to tell.
    if live::is_live(&metadata) && !live::ffmpeg_available() {
        turto_say(ctx, NoFfmpeg).await?;
        return Ok(());
    }

    let title = metadata.title.clone().unwrap_or_default();

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

    match queue_type {
        QueueType::Front => guild_data.playlist.push_front(track),
        QueueType::Back => guild_data.playlist.push_back(track),
    }
    drop(guild_data);
    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!("enqueue single success");

    turto_say(ctx, Queue { title: &title }).await?;
    Ok(())
}
