use crate::{
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::misc::sha256_now,
};
use serenity::{
    builder::{CreateEmbed, CreateEmbedAuthor},
    prelude::Mentionable,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Display the information about this bot.",
    long = "Display the information about this bot."
)]
#[poise::command(slash_command, guild_only)]
#[instrument(
    name = "about",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn about(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let mut embed = about_embed();
    if let Some(owner) = ctx.data().config.owner {
        embed = embed.field("Owner of this bot", owner.mention().to_string(), true);
    }

    ctx.send(poise::CreateReply::default().embed(embed)).await?;
    Ok(())
}

/// The `/about` embed. The bot is Shiba, but the music engine and its author are still
/// credited, because the bot is built on turto.
fn about_embed() -> CreateEmbed {
    CreateEmbed::new()
        .author(
            CreateEmbedAuthor::new("phoxwupsh")
                .url("https://github.com/phoxwupsh")
                .icon_url("https://avatars.githubusercontent.com/u/89735195"),
        )
        .field("Version", env!("CARGO_PKG_VERSION"), true)
        .field(
            "Nhạc chạy nhờ",
            "[turto](https://github.com/phoxwupsh/turto) của phoxwupsh",
            true,
        )
        .title("Shiba")
        .description("Bot Discord của server: nhạc, trò chơi và vài lệnh vui.")
        .url(env!("CARGO_PKG_REPOSITORY"))
        .image(format!(
            "https://opengraph.githubassets.com/{}/phoxwupsh/turto",
            sha256_now()
        ))
}

#[cfg(test)]
mod tests {
    use super::about_embed;

    /// `/about` names Shiba and still names turto and its author.
    #[test]
    fn about_names_shiba_and_credits_turto() {
        let body = serde_json::to_value(about_embed()).expect("the embed is JSON");
        let whole = body.to_string();

        assert_eq!(body["title"].as_str(), Some("Shiba"));
        assert!(whole.contains("turto"), "turto is still credited");
        assert!(whole.contains("phoxwupsh"), "its author is still credited");
    }
}
