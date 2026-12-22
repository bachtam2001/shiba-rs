use crate::{
    models::{alias::Command, alias::Context, command::CommandKind, error::CommandError},
    shiba::admin::usage,
    turto_command,
};
use poise::{CreateReply, serenity_prelude::CreateEmbed};
use tracing::{Span, instrument};

/// Discord's hard limit on the number of a command argument's choices, so `/help` offers at
/// most this many names for what was typed.
const MAX_SUGGESTIONS: usize = 25;

/// The commands `/help` may offer for `partial`: every command of the bot whose name starts
/// with it, ignoring case.
///
/// Autocomplete rather than a choice list, so the argument is not capped by how many
/// commands the bot has -- every command is offered, and the typed prefix is what narrows
/// the list down.
pub fn matching(commands: &[Command], partial: &str) -> Vec<String> {
    let typed = partial.to_lowercase();

    let mut names: Vec<String> = commands
        .iter()
        .map(|command| command.name.clone())
        .filter(|name| name.to_lowercase().starts_with(&typed))
        .collect();
    names.sort_unstable();
    // `/help` and `>help` are two commands of one name.
    names.dedup();
    names.truncate(MAX_SUGGESTIONS);
    names
}

/// [`matching`] as poise's autocomplete callback: the framework hands over the partial
/// argument, and the names go back as suggestions.
pub async fn complete_command(ctx: Context<'_>, partial: &str) -> Vec<String> {
    matching(&ctx.framework().options().commands, partial)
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

/// What a name typed after `help` refers to.
pub enum Found<'a> {
    /// A command with its own help text.
    Registered(CommandKind),
    /// A command outside the registry, described only by the overview.
    Other(&'a Command),
}

/// Find a command by its name or an alias. Only the first word counts, so `pl save` is `pl`.
///
/// A registered name wins over an alias: `queue` is a command and also an alias of `playlist`.
pub fn find<'a>(commands: &'a [Command], typed: &str) -> Option<Found<'a>> {
    let name = typed.split_whitespace().next()?;
    if let Some(kind) = CommandKind::from_name(name) {
        return Some(Found::Registered(kind));
    }

    let command = commands.iter().find(|command| {
        std::iter::once(&command.name)
            .chain(&command.aliases)
            .any(|own| own.eq_ignore_ascii_case(name))
    })?;
    Some(match CommandKind::from_name(&command.name) {
        Some(kind) => Found::Registered(kind),
        None => Found::Other(command),
    })
}

/// The help embed of the command named `name`, in the caller's locale. Shared by `/help`
/// and Shiba's `>help <command>`.
pub fn command_embed(ctx: Context<'_>, name: &str) -> Result<CreateEmbed, CommandError> {
    let commands = &ctx.framework().options().commands;
    let found = find(commands, name).ok_or(CommandError::InvalidOperation {
        cause: "lệnh không có tên đó",
    })?;

    Ok(match found {
        Found::Registered(kind) => ctx.data().help.resolve(ctx.locale(), kind).create_embed(),
        Found::Other(command) => CreateEmbed::new()
            .title(&command.name)
            .description(usage(command, &ctx.data().config.shiba.prefix)),
    })
}
