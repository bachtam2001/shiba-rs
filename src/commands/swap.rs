use crate::{
    message::TurtoMessageKind::{InvalidMoveRange, SwapSuccess},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Trade two songs in the queue.",
    long = "Trade the songs at positions `from` and `to` in the queue, both counted from 1. Both positions have to be inside the queue; the other songs stay where they are."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "swap",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none()),
    fields(from, to)
)]
pub async fn swap(
    ctx: Context<'_>,
    #[description = "Position of the first song, counted from 1"]
    #[min = 1]
    from: usize,
    #[description = "Position of the second song, counted from 1"]
    #[min = 1]
    to: usize,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Both positions are checked against the same guard, which goes before the write.
    let (swapped, length) = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        (
            guild_data.playlist.swap(from, to),
            guild_data.playlist.len(),
        )
    };

    if !swapped {
        tracing::info!(from, to, length, "the positions are outside the queue");
        turto_say(ctx, InvalidMoveRange { from, to, length }).await?;
        return Ok(());
    }

    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!(from, to, "swap success");

    turto_say(ctx, SwapSuccess { from, to }).await?;
    Ok(())
}
