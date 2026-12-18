use crate::{
    message::TurtoMessageKind::SetRepeat,
    models::{alias::Context, error::CommandError, toggle::ToggleOption},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

/// What repeating ends up as, from the argument: `on` and `off` set it, and no argument
/// flips the server's own setting -- the way `>loop` toggled it, since the command has
/// nothing to ask for.
pub fn resolved(current: bool, toggle: Option<ToggleOption>) -> bool {
    match toggle {
        Some(ToggleOption::On) => true,
        Some(ToggleOption::Off) => false,
        None => !current,
    }
}

#[turto_command(
    short = "Toggle repeating",
    long = "Enable (`on`) or disable (`off`) repeating. When repeating is enabled, turto will repeatly playing the currently playing item.\n\
            - With no argument, the server's own setting is flipped, on or off."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("loop"))]
#[instrument(
    name = "repeat",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(?toggle)
)]
pub async fn repeat(
    ctx: Context<'_>,
    #[description = "Can be `on` or `off`, to toggle repeat function. With no argument, the current setting is flipped"]
    toggle: Option<ToggleOption>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // One guard sets the flag and reads the old one; it is dropped before the write.
    let repeat = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        let repeat = resolved(guild_data.config.repeat, toggle);
        guild_data.config.repeat = repeat;

        repeat
    };

    crate::db::persist(ctx.data(), guild_id).await;

    turto_say(ctx, SetRepeat(repeat)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolved;
    use crate::models::toggle::ToggleOption;

    /// `on` and `off` set the flag as asked.
    #[test]
    fn an_argument_sets_the_flag() {
        assert!(resolved(false, Some(ToggleOption::On)));
        assert!(resolved(true, Some(ToggleOption::On)));
        assert!(!resolved(true, Some(ToggleOption::Off)));
        assert!(!resolved(false, Some(ToggleOption::Off)));
    }

    /// `>loop` with no argument turned repeating over, both ways.
    #[test]
    fn no_argument_flips_the_servers_own_setting() {
        assert!(resolved(false, None));
        assert!(!resolved(true, None));
    }
}
