use crate::{
    commands::create_commands,
    handlers::{
        SerenityEventHandler,
        before::{command_check, pre_command},
        error::on_error,
    },
    models::{data::Data, guild::Guilds},
    shiba,
};
use poise::{Framework, FrameworkOptions};
use serenity::{
    Client,
    all::{ClientBuilder, CreateAllowedMentions},
    prelude::GatewayIntents,
};
use songbird::SerenityInit;
use sqlx::sqlite::SqlitePool;
use std::sync::Arc;
use tracing::{error, info};

pub struct Turto {
    client: Client,
    guild_data: Arc<Guilds>,
    db: SqlitePool,
}

impl Turto {
    pub async fn new(token: impl AsRef<str>, data: Data) -> Result<Self, serenity::Error> {
        // Shiba's text commands are appended to turto's own, they are registered as plain
        // prefix commands and never feed `/help`.
        let mut commands = create_commands(&data.config, &data.help);
        commands.extend(shiba::commands());

        let options = FrameworkOptions {
            commands,
            command_check: Some(command_check),
            on_error,
            pre_command,
            // Every reply is safe to send: no `@everyone`, no role and no user ping unless a
            // reply asks for its own (the winner of `>roll`).
            allowed_mentions: Some(reply_mentions()),
            prefix_options: poise::PrefixFrameworkOptions {
                prefix: Some(data.config.shiba.prefix.clone()),
                case_insensitive_commands: true,
                ..Default::default()
            },
            ..Default::default()
        };

        let guild_data = data.guilds.clone();
        let db = data.db.clone();

        let serenity_event_handler = SerenityEventHandler {
            playing: data.playing.clone(),
            guild_data: data.guilds.clone(),
            games: data.games.clone(),
            idle: data.idle.clone(),
        };
        let framework = Framework::builder()
            .setup(|ctx, _ready, framework| {
                Box::pin(async move {
                    poise::builtins::register_globally(ctx, &framework.options().commands).await?;
                    Ok(data)
                })
            })
            .options(options)
            .build();
        // Prefix commands see nothing without the message content of every message.
        let intents = GatewayIntents::non_privileged() | GatewayIntents::MESSAGE_CONTENT;
        let client = ClientBuilder::new(token, intents)
            .framework(framework)
            .event_handler(serenity_event_handler)
            .register_songbird()
            .await?;

        Ok(Self {
            client,
            guild_data,
            db,
        })
    }

    pub async fn start(&mut self) -> Result<(), serenity::Error> {
        self.client.start().await
    }

    /// Store every server's row before the process ends. Every change is already written
    /// by [`crate::db::persist`]; this is the last one, and the one that closes the file.
    pub async fn shutdown(&mut self) {
        self.client.shard_manager.shutdown_all().await;
        match self.guild_data.save_db(&self.db).await {
            Ok(servers) => info!(servers, "data saved"),
            Err(err) => error!(error = ?err, "failed to save data"),
        }
    }
}

/// The mentions every reply is allowed to carry: none.
///
/// Shiba's replies carry what players typed -- a name, a search, a guess -- so a reply that
/// let `@everyone` or a role through would let a player ping the whole server from inside a
/// sentence. A reply that means to ping somebody, like the winner of `>roll`, sets its own.
pub fn reply_mentions() -> CreateAllowedMentions {
    CreateAllowedMentions::new()
}

#[cfg(test)]
mod tests {
    use super::reply_mentions;

    /// The framework default pings nobody: no `@everyone`, no role, no user.
    #[test]
    fn the_default_reply_pings_nobody() {
        let body = serde_json::to_value(reply_mentions()).expect("the mentions are JSON");

        assert_eq!(
            body["parse"].as_array().map(Vec::len),
            Some(0),
            "nothing in a message is parsed as a mention"
        );
        assert_eq!(
            body["users"].as_array().map(Vec::len),
            Some(0),
            "no user is named"
        );
        assert_eq!(
            body["roles"].as_array().map(Vec::len),
            Some(0),
            "no role is named"
        );
    }
}
