// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]
//! `/radio <name>`: a live station from radio-browser.info, played as a live stream.
//!
//! The stations of that name are listed with a button each, the way `/search` does, and the
//! one pressed is played ([`crate::commands::play::switch_to`]): at once, in place of
//! whatever is playing. That path sends a live source to ffmpeg, names it `🔴 LIVE`, and
//! says so when ffmpeg is missing. Any `.m3u8` link also works with plain
//! `/play`, so this command is only the name lookup.

use crate::{
    commands::search::{SearchResult, choose},
    models::{alias::Command, alias::Context, error::CommandError},
    shiba,
    utils::radio,
    ytdl::YouTubeDl,
};

/// Names worth searching, by style: every one had a playing station on 2026-12-22. They are
/// search words and not links, so a station that moves is still found.
const SUGGESTIONS: &str = "\
**Việt Nam:** `vov`, `fm hanoi`, `zing bolero`, `cherry radio`, `99.8`, `rfi tiếng việt`
**EDM:** `ncs`, `dance wave`, `sunshine live`, `defected`, `trancebase`, `electro swing`
**Bass, phonk:** `dubstep`, `uturn`, `phonk`
**Synthwave:** `nightride`, `night drive`
**Chill:** `chillofi`, `chillhop`, `somafm`, `radio paradise`
**Anime, Nhật, Hàn:** `anime`, `vocaloid`, `gensokyo`, `listen.moe`, `j-pop`, `kpop`, `big b radio`
**Pop:** `bbc radio 1`, `capital fm`, `kiss fm`, `nrj`
**Rock, metal:** `rock antenne`, `metal`, `triple j`
**Nhạc game:** `rainwave`
**Jazz, cổ điển, tổng hợp:** `fip`, `classic fm`, `kexp`";

/// `/radio` with no name: what it takes, and what to try. The prefix is the server's own.
fn usage_with(prefix: &str) -> String {
    format!(
        "Đài nào? Gõ `{prefix}radio <tên đài>` rồi bấm số để chọn, chẳng hạn `{prefix}radio vov3`. Mỗi trang 5 đài, bấm ◀ ▶ để xem thêm. Chọn đài là chuyển sang nghe ngay, khỏi cần `{prefix}skip`. Mấy tên nghe được:\n\n{SUGGESTIONS}\n\nCòn khoảng 70.000 đài khác trên radio-browser, cứ gõ tên mà tìm."
    )
}

/// No station of that name is still running.
const NO_STATION: &str = "Không tìm thấy đài nào còn chạy được <:pepe_suicide:758735705882361887>";

/// List the stations radio-browser has for `name` and play the one the caller presses.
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

    let found: Vec<SearchResult> = radio::search(name)
        .await?
        .into_iter()
        .map(|station| SearchResult {
            title: station.name,
            url: station.url,
            owner: None,
        })
        .collect();

    // One match leaves nothing to choose, so it plays without asking.
    let station = match found.as_slice() {
        [] => return shiba::say(ctx, NO_STATION).await,
        [only] => only,
        _ => match choose(ctx, name, &found).await? {
            Some(chosen) => chosen,
            None => return Ok(()),
        },
    };

    // A station never ends on its own, so picking one switches to it instead of queueing it
    // behind another that would have to be skipped.
    match crate::commands::play::voice_call(ctx).await? {
        Some(call) => {
            let track = YouTubeDl::live(&station.title, &station.url);
            crate::commands::play::switch_to(ctx, call, track).await
        }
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
        assert!(usage.contains("!radio vov3"));
        assert!(usage.contains("`ncs`"), "the suggestions are listed");
        assert_eq!(
            crate::shiba::text::clip(&usage),
            usage,
            "the whole list fits one message"
        );
    }
}
