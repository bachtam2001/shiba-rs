//! Shiba's own commands.
//!
//! They are plain poise prefix commands, not `#[turto_command]`: that registry feeds
//! `/help`, which Discord caps at 25 choices, and turto already uses 20. [`commands`]
//! returns them so [`crate::bot`] can append them to turto's list.

pub mod admin;
pub mod confession;
pub mod fun;
pub mod images;
pub mod random;
pub mod reddit;
pub mod text;

use crate::models::{alias::Command, alias::Context, error::CommandError};
use poise::CreateReply;
use serenity::all::{CreateAllowedMentions, CreateEmbed, MessageId, UserId};
use tracing::warn;

/// Every Shiba command, to be appended to turto's command list.
pub fn commands() -> Vec<Command> {
    vec![
        fun::mock(),
        fun::shout(),
        fun::uwuwu(),
        fun::etou(),
        fun::penis(),
        fun::simprate(),
        fun::at(),
        fun::shiba(),
        fun::corgi(),
        fun::gud(),
        fun::hasagiii(),
        fun::finee(),
        fun::tyat(),
        fun::trongtruonghop(),
        fun::dungbuon(),
        fun::thuoc(),
        images::pong(),
        images::luvu(),
        images::hugmeuwu(),
        images::kkk(),
        random::roll(),
        random::rollroom(),
        random::listroom(),
        random::choose(),
        random::remain_turn(),
        admin::help(),
        admin::remove_msg(),
        admin::createvote(),
        reddit::meme(),
        reddit::mademeuwu(),
        confession::confession(),
        crate::commands::collection::command(),
        crate::commands::filter::filter_command(),
        crate::commands::filter::filters_command(),
        crate::commands::guess::command(),
        crate::commands::guess::stopguess(),
        crate::commands::guess::gskip(),
        crate::commands::profile::command(),
        crate::commands::radio::command(),
        crate::commands::search::command(),
        crate::commands::topsongs::command(),
        crate::commands::leaderboard::command(),
    ]
}

/// How one person is shown in a reply: their display name where they are in the server,
/// their Discord name otherwise, and their id when the cache knows nothing about them.
///
/// The name carries no mention, so it pings nobody.
pub fn display_name(ctx: Context<'_>, user: UserId) -> String {
    let from_server = ctx.guild().and_then(|guild| {
        guild
            .members
            .get(&user)
            .map(|member| member.display_name().to_owned())
    });

    if let Some(name) = from_server {
        return name;
    }

    ctx.cache()
        .user(user)
        .map(|user| user.name.clone())
        .unwrap_or_else(|| user.get().to_string())
}

/// Post `text` as Shiba: clipped to what Discord accepts, and with nobody pinged.
pub async fn say(ctx: Context<'_>, text: &str) -> Result<(), CommandError> {
    ctx.send(
        CreateReply::default()
            .content(text::clip(text))
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;
    Ok(())
}

/// Post a message whose only content is an image, like the GIFs Shiba posts.
pub async fn say_image(ctx: Context<'_>, url: &str) -> Result<(), CommandError> {
    ctx.send(
        CreateReply::default()
            .embed(CreateEmbed::new().image(url))
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;
    Ok(())
}

/// Delete the message the command was invoked with.
///
/// A failure is logged, not returned: the reply matters more than the cleanup, and
/// the bot may simply lack the permission.
pub async fn delete_invocation(ctx: Context<'_>) {
    if let Err(error) = ctx
        .channel_id()
        .delete_message(ctx.http(), MessageId::new(ctx.id()))
        .await
    {
        warn!(error = ?error, "failed to delete the invocation message");
    }
}

/// The name Shiba puts in a reply.
///
/// An empty argument means the caller, a `<@id>` mention becomes that member's display
/// name, and anything else is used as typed.
pub fn resolve_name(ctx: Context<'_>, typed: &str) -> String {
    let mention_id = typed
        .strip_prefix("<@")
        .map(|rest| rest.trim_end_matches('>').trim_start_matches('!'))
        .and_then(|digits| digits.parse::<u64>().ok())
        .map(serenity::all::UserId::new);

    if let Some(id) = mention_id {
        let guild = ctx.guild();
        if let Some(member) = guild.as_ref().and_then(|guild| guild.members.get(&id)) {
            return member.display_name().to_owned();
        }
    }

    if typed.is_empty() {
        return ctx.author().name.to_owned();
    }
    typed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        commands::create_commands,
        models::{config::TurtoConfig, help::HelpConfig},
    };
    use std::collections::HashMap;

    /// The prefix framework dispatches by name, so two commands claiming the same name
    /// or alias would make one of them unreachable. Comparison is case-insensitive
    /// because the framework matches that way (`>UwU` and `>uwu` are the same call).
    #[test]
    fn no_two_prefix_commands_share_a_name_or_alias() {
        let config = TurtoConfig::default();
        let mut owners: HashMap<String, String> = HashMap::new();

        let mut turto = create_commands(&config, &HelpConfig::default());
        turto.extend(commands());

        // Slash-only commands never meet the prefix parser, so `>queue` may show the
        // list while `/queue` adds a song.
        for command in turto.into_iter().filter(|c| c.prefix_action.is_some()) {
            let names = std::iter::once(command.name.as_str())
                .chain(command.aliases.iter().map(String::as_str));
            for name in names {
                let key = name.to_lowercase();
                if let Some(owner) = owners.get(&key) {
                    assert_eq!(owner, &command.name, "`{name}` belongs to two commands");
                }
                owners.insert(key, command.name.clone());
            }
        }
    }
}
