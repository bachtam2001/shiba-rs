use crate::{
    message::{
        TurtoMessage,
        TurtoMessageKind::{EmptyPlaylist, Live, NextUp},
    },
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Show the song that plays after this one.",
    long = "Show the first song in the queue, which is the one that plays after the song that is playing."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("next"))]
#[instrument(
    name = "nextup",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn nextup(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Read the name under the same guard, and let it go before replying.
    let next = {
        let guild_data = ctx.data().guilds.entry(guild_id).or_default();

        // A live item is named under the marker before its name, as `/playlist` does.
        let live_label = TurtoMessage::new(ctx, Live).to_string();

        guild_data.playlist.front().map(|item| {
            if item.is_live() {
                format!(
                    "{live_label} · {}",
                    crate::ytdl::live::live_name(item.title(), item.url())
                )
            } else {
                item.title().unwrap_or_default().to_owned()
            }
        })
    };

    match next {
        Some(title) => {
            tracing::info!("showing what is next");
            turto_say(ctx, NextUp { title: &title }).await?;
        }
        None => {
            turto_say(ctx, EmptyPlaylist).await?;
        }
    }

    Ok(())
}
