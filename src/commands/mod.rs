use crate::models::{alias::Command, command::registry, config::TurtoConfig, help::HelpConfig};
use std::time::Duration;

mod about;
mod autoleave;
mod autoplay;
mod back;
mod backward;
mod ban;
mod clear;
pub mod collection;
pub mod filter;
mod forward;
mod grab;
pub mod guess;
pub mod help;
mod history;
mod insert;
mod join;
pub mod leaderboard;
mod leave;
mod lyrics;
mod move_item;
mod nextup;
mod pause;
mod play;
mod playlist;
mod playwhat;
pub mod profile;
mod queue;
pub mod radio;
mod remove;
mod removeabsent;
mod removedupes;
mod removelast;
mod removeuser;
mod repeat;
mod replay;
mod reverse;
pub mod search;
mod seek;
mod shuffle;
mod skip;
mod skipto;
mod stop;
mod swap;
pub mod topsongs;
mod unban;
mod volume;

pub fn create_commands(config: &TurtoConfig, help_config: &HelpConfig) -> Vec<Command> {
    let command_cooldown = Duration::from_secs(config.command_delay);

    registry()
        .iter()
        .map(|kind| {
            let mut command = (kind.entry().build)();

            // Default-locale descriptions for the slash command preview and its parameters.
            let default = help_config.resolve(None, *kind);
            command.description = Some(default.short_description.to_owned());
            for param in command.parameters.iter_mut() {
                if let Some(desc) = default.parameters.get(param.name.as_str()) {
                    param.description = Some(desc.to_string());
                }
            }

            // Localized descriptions, applied only where a locale actually provides them.
            for over in help_config.locale_overrides(*kind) {
                if let Some(short_desc) = over.short_description() {
                    command
                        .description_localizations
                        .insert(over.locale.to_owned(), short_desc.to_owned());
                }
                for param in command.parameters.iter_mut() {
                    if let Some(param_desc) = over.parameter(&param.name) {
                        param
                            .description_localizations
                            .insert(over.locale.to_owned(), param_desc.to_owned());
                    }
                }
            }

            // Per-command cooldown.
            command.cooldown_config.write().unwrap().guild = Some(command_cooldown);

            command
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::{commands::help::matching, models::command::registry};
    use std::collections::HashSet;

    /// Every command's registration must match its real [`poise::command`] signature:
    /// same command name and same set of parameter names. The macro guarantees this by
    /// construction; this test fails loudly if that ever breaks.
    #[test]
    fn registration_matches_command_signature() {
        for kind in registry() {
            let entry = kind.entry();
            let command = (entry.build)();

            assert_eq!(entry.name, command.name, "command name mismatch");

            let real: HashSet<&str> = command.parameters.iter().map(|p| p.name.as_str()).collect();
            let documented: HashSet<&str> = entry.parameters.iter().map(|p| p.name).collect();
            assert_eq!(
                real, documented,
                "parameter mismatch for command `{}`",
                entry.name
            );
        }
    }

    /// `/help` takes its command name by autocomplete instead of a choice list, so no
    /// command is left out to fit a limit: every command is offered when its
    /// name is typed.
    #[test]
    fn every_command_is_offered_by_the_help_autocomplete() {
        let commands = crate::bot::all_commands(&Default::default(), &Default::default());
        for command in &commands {
            assert!(
                matching(&commands, &command.name).contains(&command.name),
                "`{}` is not offered by the `/help` autocomplete",
                command.name
            );
        }

        // The typed prefix is what keeps the suggestions inside Discord's 25.
        assert_eq!(matching(&commands, "sk"), vec!["skip", "skipto"]);

        let everything = matching(&commands, "");
        assert!(
            everything.len() <= 25,
            "`/help` offers {} suggestions, Discord allows at most 25",
            everything.len()
        );
    }
}
