use crate::{
    message::TurtoMessageKind::Reversed,
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Turn the queue around.",
    long = "Reverse the order of the queue, so the song that was last plays next. The song that is playing is left alone."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "reverse",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn reverse(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        guild_data.playlist.reverse();
    }

    // The guard is dropped by the block above, so the write does not hold it.
    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!("reverse success");

    turto_say(ctx, Reversed).await?;
    Ok(())
}
