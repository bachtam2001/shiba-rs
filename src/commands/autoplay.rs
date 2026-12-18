use crate::{
    message::TurtoMessageKind::SetAutoplay,
    models::{alias::Context, error::CommandError, toggle::ToggleOption},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Toggle autoplay from the YouTube mix of the last song.",
    long = "Enable (`on`) or disable (`off`) autoplay. When autoplay is enabled and the playlist runs out, Shiba carries on with the mix YouTube keeps for the song that just ended, skipping the songs this server already played. Repeat still wins over autoplay, and autoplay wins over leaving an empty queue.\n\
            - `on`: keep playing after the playlist is empty\n\
            - `off`: stop and leave, as automatic leaving decides"
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "autoplay",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn autoplay(
    ctx: Context<'_>,
    #[description = "Toggle autoplay, refer to help command for usage"] toggle: Option<
        ToggleOption,
    >,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // One guard sets the flag and reads the old one; it is dropped before the write.
    let autoplay = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        let autoplay = match toggle {
            Some(ToggleOption::On) => true,
            Some(ToggleOption::Off) => false,
            // With no argument the server's own setting is flipped, the way `>loop` did.
            None => !guild_data.config.autoplay,
        };
        guild_data.config.autoplay = autoplay;

        autoplay
    };

    crate::db::persist(ctx.data(), guild_id).await;

    turto_say(ctx, SetAutoplay(autoplay)).await?;
    Ok(())
}
