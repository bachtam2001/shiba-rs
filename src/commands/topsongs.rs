//! `/topsongs [week|month|all]`, prefix `>top`: the most played songs of one server.
//!
//! Every song that started is one row in `plays` ([`crate::models::stats`]), so the top is
//! counted over a week, over a month or over everything, by link: the same song played three
//! times is one line with three times on it.

use crate::{
    models::{alias::Command, alias::Context, error::CommandError, stats},
    shiba,
};
use chrono::Utc;

use tracing::warn;

/// How many songs a list holds.
pub const LISTED: i64 = 10;

/// No song was played in the window.
const NO_SONGS: &str = "Chưa có bài nào được phát hết <:meow_glance:758735706360774666>";

/// The word typed is not a window.
const BAD_PERIOD: &str =
    "Nhập vào đàng hoàng coi: `week`, `month` hay `all` thôi <:meow_glance:758735706360774666>";

/// A failure of the database.
const STORAGE_FAILED: &str = "Database lỗi rồi, thử lại sau <:pepe_suicide:758735705882361887>";

/// How far back `>topsongs` counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// Seven days.
    Week,
    /// Thirty days.
    Month,
    /// Every play ever kept.
    All,
}

impl Period {
    /// A word typed into the command, whatever its case; [`None`] when it is not a window.
    pub fn from_arg(arg: &str) -> Option<Self> {
        match arg.trim().to_lowercase().as_str() {
            "week" => Some(Self::Week),
            "month" => Some(Self::Month),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    /// Days back from now, and nothing at all for [`Period::All`].
    pub fn days(self) -> Option<i64> {
        match self {
            Self::Week => Some(7),
            Self::Month => Some(30),
            Self::All => None,
        }
    }

    /// The heading of a list, in Shiba's words.
    pub fn heading(self) -> &'static str {
        match self {
            Self::Week => "Bài nghe nhiều nhất server trong tuần này:",
            Self::Month => "Bài nghe nhiều nhất server trong tháng này:",
            Self::All => "Bài nghe nhiều nhất server:",
        }
    }
}

/// The most played songs of this server, over a week, a month or everything.
#[poise::command(slash_command, prefix_command, guild_only, aliases("top"))]
pub async fn topsongs(
    ctx: Context<'_>,
    #[description = "`week` cho tuần này, `month` cho tháng này, `all` cho tất cả"] period: Option<
        String,
    >,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Nothing typed is the whole history; a word that is not a window is said so.
    let period = match period
        .as_deref()
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        None => Period::All,
        Some(word) => match Period::from_arg(word) {
            Some(period) => period,
            None => return shiba::say(ctx, BAD_PERIOD).await,
        },
    };

    let since = period
        .days()
        .map(|days| Utc::now().timestamp() - days * stats::DAY)
        .unwrap_or(stats::ALL_TIME);

    let top = match stats::top_songs(&ctx.data().db, guild_id, since, LISTED).await {
        Ok(top) => top,
        Err(error) => {
            warn!(error = ?error, "the top songs could not be read");
            return shiba::say(ctx, STORAGE_FAILED).await;
        }
    };

    if top.is_empty() {
        return shiba::say(ctx, NO_SONGS).await;
    }

    let lines: Vec<String> = top
        .iter()
        .enumerate()
        .map(|(index, (title, times))| format!("{}. **{title}** ({times} lần)", index + 1))
        .collect();

    shiba::say(ctx, &format!("{}\n{}", period.heading(), lines.join("\n"))).await
}

/// `/topsongs` as it is registered. It is not in the `#[turto_command]` registry, so its
/// description is set here, the way [`crate::commands::radio::command`] does it.
pub fn command() -> Command {
    let mut command = topsongs();
    command.description = Some("Mấy bài server nghe nhiều nhất".to_owned());

    command
}

#[cfg(test)]
mod tests {
    use super::{Period, command};

    /// The name the prefix parser and the slash registration dispatch on carries a
    /// description, so the command is not listed bare.
    #[test]
    fn the_command_is_described_and_reachable_by_prefix() {
        let command = command();

        assert_eq!(command.name, "topsongs");
        assert_eq!(command.aliases, vec!["top".to_owned()]);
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

    /// A week is seven days and a month is thirty, whatever the case it was typed in.
    #[test]
    fn the_windows_are_the_days_they_are_called_by() {
        assert_eq!(Period::from_arg("week"), Some(Period::Week));
        assert_eq!(Period::from_arg(" WEEK "), Some(Period::Week));
        assert_eq!(Period::from_arg("month"), Some(Period::Month));
        assert_eq!(Period::from_arg("all"), Some(Period::All));

        assert_eq!(Period::Week.days(), Some(7));
        assert_eq!(Period::Month.days(), Some(30));
        assert_eq!(
            Period::All.days(),
            None,
            "everything is not counted back from now"
        );

        assert_eq!(
            Period::from_arg("năm"),
            None,
            "a year is not a window of this list"
        );
        assert_eq!(Period::from_arg(""), None);
    }

    /// A heading says which window the list covers, and none for the whole history.
    #[test]
    fn a_heading_names_the_window_it_covers() {
        assert!(Period::Week.heading().contains("tuần này"));
        assert!(Period::Month.heading().contains("tháng này"));
        assert!(!Period::All.heading().contains("tất cả"));
    }
}
