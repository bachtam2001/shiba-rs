use super::forward::{DEFAULT_SECONDS, seek_relative};
use crate::{
    models::{alias::Context, error::CommandError},
    turto_command,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Go back in the song that is playing.",
    long = "Move `seconds` back in the song that is playing, `seconds` ten by default. The position is kept inside the song, so it never runs before its start."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("bw"))]
#[instrument(
    name = "backward",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(seconds)
)]
pub async fn backward(
    ctx: Context<'_>,
    #[description = "How many seconds to move back, ten by default"]
    #[min = 0]
    seconds: Option<u64>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    // The same seek as `/forward`, in the other direction.
    seek_relative(ctx, seconds.unwrap_or(DEFAULT_SECONDS), false).await
}
