use crate::{
    models::{alias::Context, command::CommandKind, command::registry, error::CommandError},
    turto_command,
};
use poise::{CreateReply, serenity_prelude::CreateEmbed};
use tracing::{Span, instrument};

/// Discord's hard limit on the number of a command argument's choices, so `/help` offers at
/// most this many names for what was typed.
const MAX_SUGGESTIONS: usize = 25;

/// The commands `/help` may offer for `partial`: every registered command whose name starts
/// with it, ignoring case.
///
/// Autocomplete rather than a choice list, so the argument is not capped by how many
/// commands the bot has -- every command is offered, and the typed prefix is what narrows
/// the list down.
pub fn matching(partial: &str) -> Vec<String> {
    let typed = partial.to_lowercase();

    registry()
        .iter()
        .map(|kind| kind.name())
        .filter(|name| name.to_lowercase().starts_with(&typed))
        .take(MAX_SUGGESTIONS)
        .map(str::to_owned)
        .collect()
}

/// [`matching`] as poise's autocomplete callback: the framework hands over the partial
/// argument, and the names go back as suggestions.
pub async fn complete_command(_ctx: Context<'_>, partial: &str) -> Vec<String> {
    matching(partial)
}

#[turto_command(
    short = "Look up how to use each command",
    long = "Look up how to use each command, `command` is the command to look up."
)]
#[poise::command(slash_command, guild_only)]
#[instrument(
    name = "help",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(%command)
)]
pub async fn help(
    ctx: Context<'_>,
    #[description = "The command to look up"]
    #[autocomplete = "complete_command"]
    command: String,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    ctx.send(CreateReply::default().embed(command_embed(ctx, &command)?))
        .await?;
    Ok(())
}

/// The help embed of the command named `name`, in the caller's locale. Shared by `/help`
/// and Shiba's `>help <command>`.
pub fn command_embed(ctx: Context<'_>, name: &str) -> Result<CreateEmbed, CommandError> {
    let kind = CommandKind::from_name(name.trim()).ok_or(CommandError::InvalidOperation {
        cause: "lệnh không có tên đó",
    })?;

    Ok(ctx.data().help.resolve(ctx.locale(), kind).create_embed())
}
