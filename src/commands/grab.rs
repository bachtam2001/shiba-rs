use crate::{
    message::TurtoMessageKind::{GrabDmClosed, NotPlaying},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use serenity::all::CreateMessage;
use tracing::{Span, instrument};

#[turto_command(
    short = "Send the song that is playing to you in direct messages.",
    long = "Send the title and the link of the song that is playing to you in direct messages. Nothing arrives when your direct messages are closed."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "grab",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn grab(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone out and release the guard before awaiting the extract: `playing` is one map
    // shared by every guild.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.ytdlfile.clone());
    let Some(ytdlfile) = current else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    let metadata = ytdlfile.fetch_metadata().await?;
    let url = metadata
        .webpage_url
        .as_deref()
        .unwrap_or(&metadata.url)
        .to_owned();
    let title = metadata.title.clone().unwrap_or_else(|| url.clone());

    // A closed inbox is the one failure worth telling the caller about: it is their own
    // setting, and nothing else would let the message through.
    match ctx
        .author()
        .id
        .direct_message(
            ctx.serenity_context(),
            CreateMessage::new().content(format!("{title}\n{url}")),
        )
        .await
    {
        Ok(_) => tracing::info!(url, "sent the current song"),
        Err(err) => {
            tracing::warn!(error = %err, "the direct message could not be sent");
            turto_say(ctx, GrabDmClosed).await?;
        }
    }

    Ok(())
}
