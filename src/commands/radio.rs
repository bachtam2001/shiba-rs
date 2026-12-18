// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]
//! `/radio <name>`: a live station from radio-browser.info, queued as a live stream.
//!
//! The station is looked up by name and played like `/play` does
//! ([`crate::commands::play::start_or_queue`]): at once when nothing is playing, at the
//! end of the queue otherwise. That path sends a live source to ffmpeg, names it
//! `🔴 LIVE`, and says so when ffmpeg is missing. Any `.m3u8` link also works with plain
//! `/play`, so this command is only the name lookup.

use crate::{
    models::{alias::Command, alias::Context, error::CommandError},
    shiba,
    utils::radio,
};

/// `/radio` with no name: what it takes. The prefix is the server's own.
fn usage_with(prefix: &str) -> String {
    format!(
        "Đài nào? `{prefix}radio vov` mở VOV1, `{prefix}radio vov3` mở VOV3, `{prefix}radio <tên đài>` tìm trên radio-browser"
    )
}

/// No station of that name is still running.
const NO_STATION: &str = "Không tìm thấy đài nào còn chạy được <:pepe_suicide:758735705882361887>";

/// Play the first station radio-browser lists for `name`.
#[poise::command(slash_command, prefix_command, guild_only)]
pub async fn radio(
    ctx: Context<'_>,
    #[description = "Tên đài, chẳng hạn `vov`, `vov3` hay `vov giao thong`"]
    #[rest]
    name: Option<String>,
) -> Result<(), CommandError> {
    let Some(name) = name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return shiba::say(ctx, &usage_with(&ctx.data().config.shiba.prefix)).await;
    };

    // The station list comes over the network, so the reply is deferred first.
    ctx.defer().await?;

    let Some(station) = radio::search(name).await?.into_iter().next() else {
        return shiba::say(ctx, NO_STATION).await;
    };

    // A station plays at once when nothing is playing, like `/play`, and goes to the end
    // of the queue otherwise; the play path routes a live source to ffmpeg.
    match crate::commands::play::voice_call(ctx).await? {
        Some(call) => crate::commands::play::start_or_queue(ctx, call, &station.url).await,
        None => Ok(()),
    }
}

/// `/radio` as it is registered. It is not in the `#[turto_command]` registry, so its
/// description is set here, the way [`crate::commands::collection::command`] does it.
pub fn command() -> Command {
    let mut command = radio();
    command.description = Some("Phát một đài phát thanh trực tiếp, tìm theo tên".to_owned());

    command
}

#[cfg(test)]
mod tests {
    /// The name the prefix parser and the slash registration dispatch on carries a
    /// description, so the command is not listed bare.
    #[test]
    fn the_command_is_described() {
        let command = super::command();

        assert_eq!(command.name, "radio");
        assert!(
            command
                .description
                .as_deref()
                .is_some_and(|description| !description.is_empty()),
            "the command has a description"
        );
        assert!(
            command.prefix_action.is_some(),
            "the command is reachable by prefix"
        );
    }

    /// The ways in are written with the server's own prefix, never a hardcoded `>`.
    #[test]
    fn the_usage_uses_the_configured_prefix() {
        let usage = super::usage_with("!");

        assert!(
            !usage.contains(">radio"),
            "no command is written with a hardcoded `>`: {usage}"
        );
        assert!(usage.contains("!radio vov"));
        assert!(usage.contains("!radio vov3"));
    }
}
