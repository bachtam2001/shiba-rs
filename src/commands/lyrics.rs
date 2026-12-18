// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]

use crate::{
    message::{
        TurtoMessage,
        TurtoMessageKind::{LiveLyrics, LyricsCut, LyricsNotFound, NotPlaying},
    },
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::{
        lyrics::{EMBED_LIMIT, clean_title, search, split_lyrics},
        turto_say,
    },
};
use poise::CreateReply;
use serenity::all::{CreateAllowedMentions, CreateEmbed};
use tracing::{Span, instrument};

/// How many embeds the lyrics may take. Each one holds [`EMBED_LIMIT`] characters, so
/// anything past this is left out and said so.
const MAX_EMBEDS: usize = 3;

/// Discord's limit on an embed title, so a long song name is cut rather than refused.
const TITLE_LIMIT: usize = 128;

#[turto_command(
    short = "Show the lyrics of the song that is playing, or of one you name.",
    long = "Show the lyrics of the song that is playing, or of the song `song` you name. The title is cleaned before the lookup, so a `(Official MV)` or an `ft.` part is not searched for. Long lyrics are split over at most three messages."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "lyrics",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(query)
)]
pub async fn lyrics(
    ctx: Context<'_>,
    #[description = "Optional, the song to look up"]
    #[rename = "song"]
    #[rest]
    query: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Clone out and release the guard before awaiting: `playing` is one map shared by
    // every guild, and holding it read-locked across the lookup blocks the write
    // `player::spawn_playback` needs to start a track anywhere.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| playing.ytdlfile.clone());

    // A song named on the command line wins over what is playing, whatever is playing.
    // Without one, the song that is playing is looked up -- and a live stream has no
    // recorded words, so there is nothing to look up for it.
    let searched = match query {
        Some(query) => Some(clean_title(&query)),
        None => match current {
            Some(ytdlfile) if ytdlfile.is_live() => {
                turto_say(ctx, LiveLyrics).await?;
                return Ok(());
            }
            Some(ytdlfile) => ytdlfile.title().map(clean_title),
            None => None,
        },
    };

    let Some(searched) = searched.filter(|searched| !searched.is_empty()) else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // The lookup goes to lrclib over the network, so the reply is deferred first.
    ctx.defer().await?;

    let Some((name, lyrics)) = search(&searched).await? else {
        // The reply carries what the caller typed, so nobody is pinged.
        send_text(
            ctx,
            TurtoMessage::new(ctx, LyricsNotFound { query: &searched }),
        )
        .await?;
        return Ok(());
    };

    let pieces = split_lyrics(&lyrics, EMBED_LIMIT);

    for (index, piece) in pieces.iter().enumerate().take(MAX_EMBEDS) {
        let mut embed = CreateEmbed::new().description(piece);

        // Only the first message names the song; the rest are its continuation.
        if index == 0 {
            embed = embed.title(name.chars().take(TITLE_LIMIT).collect::<String>());
        }

        ctx.send(
            CreateReply::default()
                .embed(embed)
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await?;
    }

    if pieces.len() > MAX_EMBEDS {
        send_text(ctx, TurtoMessage::new(ctx, LyricsCut)).await?;
    }

    Ok(())
}

/// Post a rendered message with nobody pinged, so text the caller typed cannot mention
/// anyone.
async fn send_text(ctx: Context<'_>, message: TurtoMessage<'_>) -> Result<(), CommandError> {
    ctx.send(
        CreateReply::default()
            .content(message.to_string())
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;

    Ok(())
}
