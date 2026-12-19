use crate::{
    message::TurtoMessageKind::{NothingToRemove, Remove},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Take the last song out of the queue.",
    long = "Take the last song of the queue out of it, which undoes the last song that was queued."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("undo"))]
#[instrument(
    name = "removelast",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn removelast(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // The name is read under the same guard that takes the song out, and the guard goes
    // before the database write.
    let removed = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        let title = guild_data
            .playlist
            .back()
            .map(|item| item.title().unwrap_or_default().to_owned());
        let count = guild_data.playlist.remove_last();

        match (title, count) {
            (Some(title), 1) => Ok(title),
            _ => Err(()),
        }
    };

    let Ok(title) = removed else {
        // The queue was empty, so there was nothing to take out of it.
        turto_say(ctx, NothingToRemove).await?;
        return Ok(());
    };

    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!(title = %title, "remove last success");

    turto_say(ctx, Remove { title: &title }).await?;
    Ok(())
}
