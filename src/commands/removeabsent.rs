use crate::{
    message::TurtoMessageKind::{BotNotInVoiceChannel, NothingToRemove, RemoveMany},
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

#[turto_command(
    short = "Take the songs of people who left out of the queue.",
    long = "Take every song in the queue that was asked for by someone no longer in the voice channel the bot is in. A song nobody asked for -- one saved before the field existed, or picked by autoplay -- stays."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("rmabsent"))]
#[instrument(
    name = "removeabsent",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn removeabsent(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // The people who count are the ones in the channel the bot is in, so the bot's own
    // voice state finds it; a server that does not list the bot still has some voice state
    // to point at.
    let bot_id = ctx.cache().current_user().id;
    let bot_channel = ctx.guild().and_then(|guild| {
        guild
            .voice_states
            .get(&bot_id)
            .and_then(|state| state.channel_id)
            .or_else(|| {
                guild
                    .voice_states
                    .values()
                    .find_map(|state| state.channel_id)
            })
    });

    let Some(bot_channel) = bot_channel else {
        turto_say(ctx, BotNotInVoiceChannel).await?;
        return Ok(());
    };

    let present = super::skip::listeners(ctx, bot_channel, bot_id);

    let removed = {
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();
        guild_data.playlist.remove_absent(&present)
    };

    if removed == 0 {
        tracing::info!(
            listening = present.len(),
            "every queued song has someone left to hear it"
        );
        turto_say(ctx, NothingToRemove).await?;
        return Ok(());
    }

    crate::db::persist(ctx.data(), guild_id).await;

    tracing::info!(listening = present.len(), removed, "remove absent success");

    // The count only: the reply carries no mention, so nobody is pinged.
    turto_say(
        ctx,
        RemoveMany {
            removed_number: removed,
        },
    )
    .await?;
    Ok(())
}
