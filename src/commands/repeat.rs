use crate::{
    message::TurtoMessageKind::SetRepeat,
    models::{
        alias::Context,
        error::CommandError,
        guild::repeat::{RepeatMode, resolve},
    },
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Toggle repeating",
    long = "Repeat `song` (the song that is playing), `queue` (every finished song goes back to the end) or `off`.\n\
            - With no argument, the server's own setting is flipped between a song and nothing."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("loop"))]
#[instrument(
    name = "repeat",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(?mode)
)]
pub async fn repeat(
    ctx: Context<'_>,
    #[description = "`off`, `song` or `queue`. With no argument, the current setting is flipped"]
    mode: Option<RepeatMode>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // One guard sets the mode and reads the old one; it is dropped before the write.
    let mode = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        let mode = resolve(guild_data.config.repeat, mode);
        guild_data.config.repeat = mode;

        mode
    };

    crate::db::persist(ctx.data(), guild_id).await;

    turto_say(ctx, SetRepeat(mode)).await?;
    Ok(())
}
