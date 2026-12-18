//! `/filter` and `/filters`: the audio effects one server listens with.
//!
//! The effects are an `ffmpeg` filter chain over the track's bytes, so they need ffmpeg on
//! PATH; without it the command says so and playback carries on exactly as it was. Turning
//! an effect on restarts the song that is playing, at the point it had reached, through the
//! new chain. What is on lasts for the session and for every song after it.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use crate::{
    message::TurtoMessageKind::NotPlaying,
    models::{alias::Command, alias::Context, error::CommandError},
    player::{
        self, PlayContext,
        filters::{self, Effect, Request},
    },
    shiba,
    utils::turto_say,
    ytdl::live,
};
use tracing::{Span, instrument};

/// What a wrong or missing effect is answered with. The prefix is the server's own.
fn usage(ctx: Context<'_>) -> String {
    let prefix = ctx.data().config.shiba.prefix.as_str();

    format!(
        "Hiệu ứng âm thanh: `{prefix}filter [bassboost 1-5 | nightcore | vaporwave | 8d | karaoke | speed 0.5-2 | pitch 0.5-2 | tremolo | vibrato | echo]`, `{prefix}filter off`, `{prefix}filters`"
    )
}

/// Turn one effect on, or every effect off.
#[poise::command(
    slash_command,
    prefix_command,
    guild_only,
    aliases("bassboost", "nightcore", "8d", "speed", "pitch")
)]
#[instrument(
    name = "filter",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none()),
    fields(spec)
)]
pub async fn filter(
    ctx: Context<'_>,
    #[description = "Hiệu ứng muốn bật, kèm giá trị của nó; `off` để tắt hết"]
    #[rest]
    spec: Option<String>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let invoked = ctx.invoked_command_name().to_owned();
    let request = match filters::request(&invoked, spec.as_deref()) {
        Ok(request) => request,
        // A name nobody knows and a value out of range are answered the same way.
        Err(_) => return shiba::say(ctx, &usage(ctx)).await,
    };

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    let Some(call) = songbird::get(ctx.serenity_context())
        .await
        .unwrap()
        .get(guild_id)
    else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // Clone out and release the guard before awaiting: `playing` is one map shared by
    // every guild, and a read lock held across an extract blocks the write
    // `player::spawn_playback` needs to start a track anywhere.
    let current = ctx
        .data()
        .playing
        .read()
        .await
        .get(&guild_id)
        .map(|playing| {
            (
                playing.ytdlfile.clone(),
                playing.track_handle.clone(),
                playing.source_start,
            )
        });
    let Some((ytdlfile, track_handle, source_start)) = current else {
        turto_say(ctx, NotPlaying).await?;
        return Ok(());
    };

    // The position the listener has reached is in the played audio. It is read before the
    // track is restarted, and mapped onto the source with the effects about to be on.
    let position = track_handle
        .get_info()
        .await
        .map(|info| info.position.as_secs_f64())
        .unwrap_or_default();

    if matches!(request, Request::On(_)) && !live::ffmpeg_available() {
        // Nothing is turned on, so playback carries on as it was.
        return shiba::say(ctx, NO_FFMPEG).await;
    }

    // A live stream has no position to come back to, so the reply says where it starts.
    // The extract is already in hand for a track that is playing, so this costs nothing.
    let live = live::is_live(ytdlfile.fetch_metadata().await?.as_ref());

    let start = {
        // One guard does the change and reads what playback will use, and is dropped
        // before anything is awaited.
        let mut guild_data = ctx.data().guilds.entry(guild_id).or_default();

        match &request {
            // The point reached is read under the effects still on, before they change;
            // the song carries on from there with the new ones.
            Request::Off => {
                let at = filters::song_time(source_start, position, &guild_data.filters);
                guild_data.filters.turn_off();
                Some(at)
            }
            Request::On(effect) => {
                tracing::info!(effect = effect.name(), "turning an effect on");
                let at = filters::song_time(source_start, position, &guild_data.filters);
                guild_data.filters.turn_on(*effect);
                Some(at)
            }
        }
    };

    player::play_from(PlayContext::try_from(ctx)?, call, ytdlfile, start).await?;

    tracing::info!("filter applied");

    match &request {
        Request::Off => shiba::say(ctx, OFF).await,
        Request::On(effect) if live => shiba::say(ctx, &stream_applied(effect)).await,
        Request::On(effect) => shiba::say(ctx, &applied(effect)).await,
    }
}

/// What one effect is answered with: the song comes back at the point it had reached.
fn applied(effect: &Effect) -> String {
    format!(
        "Bật hiệu ứng `{}`, bài hát phát lại từ chỗ đang nghe.",
        effect.name()
    )
}

/// What one effect is answered with on a live stream, which has no point to come back to.
fn stream_applied(effect: &Effect) -> String {
    format!(
        "Bật hiệu ứng `{}`, stream trực tiếp phát lại từ đầu.",
        effect.name()
    )
}

/// The replies the command gives.
const OFF: &str = "Đã tắt hết hiệu ứng âm thanh.";
const NO_FFMPEG: &str = "Hiệu ứng âm thanh cần có ffmpeg. Cài ffmpeg rồi thử lại.";
const NOTHING_ON: &str = "Chưa bật hiệu ứng âm thanh nào.";

/// `/filters`: what the server is listening with right now.
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "filters",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
)]
pub async fn filters(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let on = ctx
        .data()
        .guilds
        .entry(guild_id)
        .or_default()
        .filters
        .clone();

    if on.is_empty() {
        return shiba::say(ctx, NOTHING_ON).await;
    }

    let names = on
        .iter()
        .map(Effect::name)
        .collect::<Vec<&'static str>>()
        .join(", ");

    shiba::say(ctx, &format!("Hiệu ứng đang bật: `{names}`")).await
}

/// The `/filter` command, described for the slash registration.
pub fn filter_command() -> Command {
    described(filter(), "Bật một hiệu ứng âm thanh cho bài đang phát.")
}

/// The `/filters` command, described for the slash registration.
pub fn filters_command() -> Command {
    described(filters(), "Xem những hiệu ứng âm thanh server đang bật.")
}

/// A command with the description Discord shows for it.
fn described(mut command: Command, description: &str) -> Command {
    command.description = Some(description.to_owned());
    command
}

#[cfg(test)]
mod tests {
    use super::{applied, stream_applied};
    use crate::player::filters::Effect;

    /// Every reply names the effect it turned on.
    #[test]
    fn the_replies_name_the_effect() {
        assert!(applied(&Effect::Nightcore).contains("nightcore"));
        assert!(applied(&Effect::BassBoost(3)).contains("bassboost"));
        assert!(stream_applied(&Effect::Echo).contains("echo"));
    }
}
