//! `/leaderboard`, prefix `>lb`: the most guess-the-song points of one server.
//!
//! The points are the ones a won round was worth -- speed, plus a point for also naming the
//! artist ([`crate::game::score`]) -- kept per server in `guess_points`
//! ([`crate::models::stats`]), so they outlive the game that scored them. The lines are the
//! scoreboard [`crate::game::scoreboard`] builds for a running game, so a `/leaderboard` and
//! the end of a game read the same way.

use crate::{
    game,
    models::{alias::Command, alias::Context, error::CommandError, stats},
    shiba,
};

use tracing::warn;

/// How many players a leaderboard lists.
pub const LISTED: i64 = 10;

/// A server where nobody has scored yet.
const NO_POINTS: &str = "Chưa có ai đoán bài được điểm nào <:meow_glance:758735706360774666>";

/// A failure of the database.
const STORAGE_FAILED: &str = "Database lỗi rồi, thử lại sau <:pepe_suicide:758735705882361887>";

/// The most points this server's players have.
#[poise::command(slash_command, prefix_command, guild_only, aliases("lb"))]
pub async fn leaderboard(ctx: Context<'_>) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    let board = match stats::leaderboard(&ctx.data().db, guild_id, LISTED).await {
        Ok(board) => board,
        Err(error) => {
            warn!(error = ?error, "the leaderboard could not be read");
            return shiba::say(ctx, STORAGE_FAILED).await;
        }
    };

    if board.is_empty() {
        return shiba::say(ctx, NO_POINTS).await;
    }

    // The names come from the cache, so no guard is held while the reply is built.
    let entries: Vec<(String, u32)> = board
        .iter()
        .map(|(user, points)| {
            // Points were only ever added, so a stored one is never negative.
            (
                shiba::display_name(ctx, *user),
                u32::try_from(*points).unwrap_or_default(),
            )
        })
        .collect();

    let pairs: Vec<(&str, u32)> = entries
        .iter()
        .map(|(name, points)| (name.as_str(), *points))
        .collect();

    shiba::say(
        ctx,
        &format!(
            "🏆 Bảng điểm đoán bài của server:\n{}",
            game::scoreboard(&pairs)
        ),
    )
    .await
}

/// `/leaderboard` as it is registered. It is not in the `#[turto_command]` registry, so its
/// description is set here, the way [`crate::commands::radio::command`] does it.
pub fn command() -> Command {
    let mut command = leaderboard();
    command.description = Some("Bảng điểm đoán bài của server".to_owned());

    command
}

#[cfg(test)]
mod tests {
    use super::{LISTED, command};

    /// The name the prefix parser and the slash registration dispatch on carries a
    /// description, so the command is not listed bare.
    #[test]
    fn the_command_is_described_and_reachable_by_prefix() {
        let command = command();

        assert_eq!(command.name, "leaderboard");
        assert_eq!(command.aliases, vec!["lb".to_owned()]);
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

    /// The board lists ten players, and no command is written with a hardcoded `>`.
    #[test]
    fn the_board_is_capped_at_ten_players() {
        assert_eq!(LISTED, 10);

        let command = command();
        assert!(
            !command
                .description
                .as_deref()
                .is_some_and(|description| description.contains('>')),
            "no command is written with a hardcoded `>`"
        );
    }
}
