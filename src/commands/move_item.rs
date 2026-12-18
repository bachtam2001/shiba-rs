use crate::{
    message::TurtoMessageKind::{InvalidMoveRange, MoveSuccess},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Move a queued song to another position.",
    long = "Move the item at position `from` in the queue to position `to`, both counted from 1. Both positions have to be inside the queue; the songs in between shift to make room."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "move",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none()),
    fields(from, to)
)]
pub async fn r#move(
    ctx: Context<'_>,
    #[description = "Position the song is at now, counted from 1"]
    #[min = 1]
    from: usize,
    #[description = "Position it should end up at, counted from 1"]
    #[min = 1]
    to: usize,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // The title is read out under the same guard that moves it, so the guard is dropped
    // before the database write.
    let moved = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        let length = guild_data.playlist.len();

        if !guild_data.playlist.move_item(from, to) {
            Err(length)
        } else {
            Ok(guild_data.playlist[to - 1]
                .title()
                .unwrap_or_default()
                .to_owned())
        }
    };

    match moved {
        Ok(title) => {
            crate::db::persist(ctx.data(), guild_id).await;

            tracing::info!(from, to, "move success");
            turto_say(
                ctx,
                MoveSuccess {
                    title: &title,
                    from,
                    to,
                },
            )
            .await?;
        }
        Err(length) => {
            tracing::info!(from, to, length, "the positions are outside the queue");
            turto_say(ctx, InvalidMoveRange { from, to, length }).await?;
        }
    }

    Ok(())
}
