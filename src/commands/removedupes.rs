use crate::{
    message::TurtoMessageKind::{NothingToRemove, RemoveMany},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Take the repeated songs out of the queue.",
    long = "Take every song out of the queue whose link was already queued earlier, keeping the first of each."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("rmdupes"))]
#[instrument(
    name = "removedupes",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn removedupes(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    let removed = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        guild_data.playlist.remove_dupes()
    };

    if removed == 0 {
        tracing::info!("the queue has no repeated song");
        turto_say(ctx, NothingToRemove).await?;
        return Ok(());
    }

    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!(removed, "remove duplicates success");

    turto_say(
        ctx,
        RemoveMany {
            removed_number: removed,
        },
    )
    .await?;
    Ok(())
}
