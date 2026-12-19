use crate::{
    message::TurtoMessageKind::{
        DifferentVoiceChannel, UserNotInVoiceChannel, VoiceChannelNotFound,
    },
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::{
        guild::{GuildUtil, VoiceChannelState},
        join_voice_channel, turto_say,
    },
};
use serenity::all::{ChannelId, ChannelType};
use tracing::{Span, instrument};

/// The voice channel `typed` names, from the server's channels: a mention (`<#123>` or
/// `#123`), a bare id, or a name matched ignoring case. Only voice channels are a
/// destination, so a text channel of the right name -- or a stage -- resolves to nothing,
/// and so does anything that names no channel at all.
pub fn find_voice_channel(
    channels: &[(ChannelId, String, ChannelType)],
    typed: &str,
) -> Option<ChannelId> {
    let typed = typed
        .trim()
        .trim_matches(['<', '>'])
        .trim_start_matches('#')
        .trim();

    if typed.is_empty() {
        return None;
    }

    // A mention or an id is digits, once the `<#` of a mention is taken off. A name that
    // happens to be digits resolves as the id, which is what a raw id typed without the
    // brackets needs.
    if typed.chars().all(|c| c.is_ascii_digit()) {
        let id = typed.parse::<u64>().ok().map(ChannelId::new)?;

        return channels
            .iter()
            .find(|(channel, _, kind)| *channel == id && *kind == ChannelType::Voice)
            .map(|(channel, _, _)| *channel);
    }

    let lowered = typed.to_lowercase();

    channels
        .iter()
        .find(|(_, name, kind)| *kind == ChannelType::Voice && name.to_lowercase() == lowered)
        .map(|(channel, _, _)| *channel)
}

/// What the bot does with the channel its caller is in, decided without awaiting: the
/// cache guard every branch reads is gone by the time any reply is sent.
enum Target {
    /// Already in the caller's channel.
    Nothing,
    /// Join the caller's channel.
    Join(ChannelId),
    /// Nobody is in a voice channel.
    NotInVoice,
    /// The bot is in another one.
    Different(ChannelId),
}

/// Where the caller's own channel puts the bot.
fn your_own_channel(ctx: Context<'_>) -> Result<Target, CommandError> {
    let bot_id = ctx.cache().current_user().id;
    let user_id = ctx.author().id;
    let guild = ctx.guild().ok_or(CommandError::GuildOnly)?;

    // Read from the cache and return owned ids; the guard drops on the way out.
    Ok(match guild.cmp_voice_channel(&bot_id, &user_id) {
        VoiceChannelState::Same(_) => Target::Nothing,
        VoiceChannelState::OnlySecond(user_vc) => Target::Join(user_vc),
        VoiceChannelState::OnlyFirst(_) | VoiceChannelState::None => Target::NotInVoice,
        VoiceChannelState::Different(bot, _) => Target::Different(bot),
    })
}

#[turto_command(
    short = "Let turto join the voice channel you are in.",
    long = "Let turto join the voice channel you are in. It has no effect if turto is already in another voice channel.\n\
            - With a `channel`, Shiba joins that one instead: a mention, an id or the name of a voice channel, matched ignoring case."
)]
#[poise::command(slash_command, prefix_command, guild_only, aliases("summon"))]
#[instrument(
    name = "join",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(?channel)
)]
pub async fn join(
    ctx: Context<'_>,
    #[description = "The voice channel to join, by mention, id or name. With none, the one you are in"]
    channel: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // A named channel is resolved here, over the server's own channels, and only a voice
    // channel is joined. Every cache guard is dropped before anything is awaited, so the
    // replies below hold no reference into the cache.
    let named = match channel {
        Some(typed) => {
            // Fetched before the cache guard below, since it may await the API.
            let member = ctx.author_member().await.ok_or(CommandError::GuildOnly)?;
            let bot_id = ctx.cache().current_user().id;
            let found = {
                let guild = ctx.guild().ok_or(CommandError::GuildOnly)?;
                // Only channels the caller may see and join are candidates, so a private
                // channel cannot be reached, or even confirmed to exist, by name.
                let channels: Vec<(ChannelId, String, ChannelType)> = guild
                    .channels
                    .values()
                    .filter(|channel| {
                        let perms = guild.user_permissions_in(channel, &member);
                        perms.view_channel() && perms.connect()
                    })
                    .map(|channel| (channel.id, channel.name.clone(), channel.kind))
                    .collect();
                // The bot is not pulled away from people listening elsewhere: it moves
                // only out of an empty channel, or one the caller is in.
                let bot_channel = guild
                    .voice_states
                    .get(&bot_id)
                    .and_then(|state| state.channel_id);
                let busy = bot_channel.filter(|&bot_channel| {
                    let mut listeners = guild.voice_states.values().filter(|state| {
                        state.channel_id == Some(bot_channel) && state.user_id != bot_id
                    });
                    let caller_there = listeners.clone().any(|s| s.user_id == member.user.id);
                    !caller_there
                        && listeners.any(|state| {
                            guild
                                .members
                                .get(&state.user_id)
                                .is_none_or(|m| !m.user.bot)
                        })
                });
                // the cache guard is dropped here
                (find_voice_channel(&channels, &typed), busy)
            };

            match found {
                (Some(channel), Some(bot)) if channel != bot => {
                    turto_say(ctx, DifferentVoiceChannel { bot }).await?;
                    return Ok(());
                }
                (Some(channel), _) => channel,
                (None, _) => {
                    turto_say(ctx, VoiceChannelNotFound { channel: &typed }).await?;
                    return Ok(());
                }
            }
        }
        None => match your_own_channel(ctx)? {
            // Already where it was asked to be.
            Target::Nothing => return Ok(()),
            Target::Join(channel) => channel,
            Target::NotInVoice => {
                turto_say(ctx, UserNotInVoiceChannel).await?;
                return Ok(());
            }
            Target::Different(bot) => {
                turto_say(ctx, DifferentVoiceChannel { bot }).await?;
                return Ok(());
            }
        },
    };

    join_voice_channel(ctx, guild_id, named).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::find_voice_channel;
    use serenity::all::{ChannelId, ChannelType};

    const LOUNGE: ChannelId = ChannelId::new(111);
    const NHAC: ChannelId = ChannelId::new(222);
    const TEXT: ChannelId = ChannelId::new(333);
    const STAGE: ChannelId = ChannelId::new(444);

    /// Two voice channels, a text channel of the same name as one of them, and a stage of
    /// that name.
    fn channels() -> Vec<(ChannelId, String, ChannelType)> {
        vec![
            (LOUNGE, "Lounge".to_string(), ChannelType::Voice),
            (NHAC, "Ca Pê Sân Khấu".to_string(), ChannelType::Voice),
            (TEXT, "lounge".to_string(), ChannelType::Text),
            (STAGE, "Lounge".to_string(), ChannelType::Stage),
        ]
    }

    /// A mention, `<#111>` and `#111`, and a bare id all name the same channel.
    #[test]
    fn a_mention_and_an_id_resolve_to_the_channel() {
        assert_eq!(find_voice_channel(&channels(), "<#111>"), Some(LOUNGE));
        assert_eq!(find_voice_channel(&channels(), "#111"), Some(LOUNGE));
        assert_eq!(find_voice_channel(&channels(), "111"), Some(LOUNGE));
        assert_eq!(find_voice_channel(&channels(), " 222 "), Some(NHAC));
    }

    /// A name matches whatever its case is, Vietnamese letters included.
    #[test]
    fn a_name_matches_ignoring_case() {
        assert_eq!(find_voice_channel(&channels(), "lounge"), Some(LOUNGE));
        assert_eq!(find_voice_channel(&channels(), "LoUnGe"), Some(LOUNGE));
        assert_eq!(
            find_voice_channel(&channels(), "ca pê sân khấu"),
            Some(NHAC)
        );
    }

    /// Only voice channels are joined: a text channel of the right name is not a
    /// destination, and nothing named what was typed resolves to nothing.
    #[test]
    fn anything_but_a_voice_channel_is_refused() {
        let only_text = vec![(TEXT, "Lounge".to_string(), ChannelType::Text)];

        assert_eq!(find_voice_channel(&only_text, "Lounge"), None);
        assert_eq!(find_voice_channel(&only_text, "333"), None);
        // A stage is a voice-shaped channel, but not the one `/join` moves to, and the
        // voice channel of the same name is what its id finds.
        assert_eq!(find_voice_channel(&channels(), "444"), None);
        assert_eq!(find_voice_channel(&channels(), "999"), None);
        assert_eq!(find_voice_channel(&channels(), "nowhere"), None);
        assert_eq!(find_voice_channel(&channels(), ""), None);
        assert_eq!(find_voice_channel(&[], "lounge"), None);
    }
}
