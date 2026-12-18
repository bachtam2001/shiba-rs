use crate::{
    message::TurtoMessageKind::{NothingToRemove, RemoveMany},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use serenity::all::User;
use tracing::{Span, instrument};

#[turto_command(
    short = "Take every song one person asked for out of the queue.",
    long = "Take every song in the queue that `user` asked for out of it. A song nobody asked for -- one saved before the field existed, or picked by autoplay -- stays."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("rmuser"))]
#[instrument(
    name = "removeuser",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(%user)
)]
pub async fn removeuser(
    ctx: Context<'_>,
    #[description = "Whose songs are taken out of the queue"] user: User,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    let removed = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        guild_data.playlist.remove_by_user(user.id)
    };

    if removed == 0 {
        tracing::info!(user = %user.id, "that person has no song in the queue");
        turto_say(ctx, NothingToRemove).await?;
        return Ok(());
    }

    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!(user = %user.id, removed, "remove by user success");

    // The count only: the reply carries no mention of the user, so nothing is pinged.
    turto_say(
        ctx,
        RemoveMany {
            removed_number: removed,
        },
    )
    .await?;
    Ok(())
}
