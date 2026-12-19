//! `/profile [@user]`, prefix `>me`: what one person has been listening to, and what they
//! scored at guess the song.
//!
//! The numbers come from the database ([`crate::models::stats`]): `plays` keeps every song
//! that started in the server, so the songs a person asked for, the length of them and the
//! [`stats::PROFILE_TOP`] most played of them are counted from there, and `guess_points`
//! holds what they scored.

use crate::{
    models::{alias::Command, alias::Context, error::CommandError, stats},
    shiba,
};
use serenity::all::UserId;
use tracing::warn;

/// A person who has never asked for a song.
const NOTHING_ASKED: &str = "Chưa kêu bài nào cả <:meow_glance:758735706360774666>";

/// A failure of the database.
const STORAGE_FAILED: &str = "Database lỗi rồi, thử lại sau <:pepe_suicide:758735705882361887>";

/// What one person has been listening to, and their guess-the-song points.
#[poise::command(slash_command, prefix_command, guild_only, aliases("me"))]
pub async fn profile(
    ctx: Context<'_>,
    #[description = "Hồ sơ của ai, mặc định là của bạn"] user: Option<UserId>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;
    let user = user.unwrap_or(ctx.author().id);

    let profile = match stats::profile(&ctx.data().db, guild_id, user).await {
        Ok(profile) => profile,
        Err(error) => {
            warn!(error = ?error, "the profile could not be read");
            return shiba::say(ctx, STORAGE_FAILED).await;
        }
    };

    let points = match stats::points_of(&ctx.data().db, guild_id, user).await {
        Ok(points) => points,
        Err(error) => {
            warn!(error = ?error, "the guess points could not be read");
            return shiba::say(ctx, STORAGE_FAILED).await;
        }
    };

    let listened = if profile.requested == 0 {
        NOTHING_ASKED.to_owned()
    } else {
        format!(
            "Đã kêu **{}** bài, nghe được **{}**",
            profile.requested,
            listened(profile.listened_secs)
        )
    };

    let mut reply = format!(
        "Hồ sơ của **{}**:\n🎵 {listened}\n🎮 Điểm đoán bài: **{points}**",
        shiba::display_name(ctx, user)
    );

    if !profile.top.is_empty() {
        let lines: Vec<String> = profile
            .top
            .iter()
            .enumerate()
            .map(|(index, (title, times))| format!("{}. **{title}** ({times} lần)", index + 1))
            .collect();

        reply.push_str(&format!("\n🎧 Top bài đã kêu:\n{}", lines.join("\n")));
    }

    shiba::say(ctx, &reply).await
}

/// How long somebody listened, in Shiba's words: `2 tiếng 5 phút`, `40 phút`, `30 giây`.
pub fn listened(secs: i64) -> String {
    let secs = secs.max(0);

    match secs {
        0..=59 => format!("{secs} giây"),
        60..=3599 => format!("{} phút", secs / 60),
        _ => format!("{} tiếng {} phút", secs / 3600, (secs % 3600) / 60),
    }
}

/// `/profile` as it is registered. It is not in the `#[turto_command]` registry, so its
/// description is set here, the way [`crate::commands::radio::command`] does it.
pub fn command() -> Command {
    let mut command = profile();
    command.description = Some("Mấy bài bạn đã kêu và điểm đoán bài của bạn".to_owned());

    command
}

#[cfg(test)]
mod tests {
    /// The name the prefix parser and the slash registration dispatch on carries a
    /// description, so the command is not listed bare.
    #[test]
    fn the_command_is_described_and_reachable_by_prefix() {
        let command = super::command();

        assert_eq!(command.name, "profile");
        assert_eq!(command.aliases, vec!["me".to_owned()]);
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

    /// A length is spoken in the biggest unit it has, and never as a negative one.
    #[test]
    fn a_length_is_spoken_in_shiba_s_words() {
        assert_eq!(super::listened(0), "0 giây");
        assert_eq!(super::listened(30), "30 giây");
        assert_eq!(super::listened(59), "59 giây");
        assert_eq!(super::listened(60), "1 phút");
        assert_eq!(super::listened(3600), "1 tiếng 0 phút");
        assert_eq!(super::listened(7325), "2 tiếng 2 phút");
        assert_eq!(
            super::listened(-5),
            "0 giây",
            "nothing negative is listened to"
        );
    }
}
