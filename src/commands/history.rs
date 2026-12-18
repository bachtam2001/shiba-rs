use crate::{
    message::{
        TurtoMessage,
        TurtoMessageKind::{InvalidPlaylistPage, Live, NoHistory},
    },
    models::{alias::Context, error::CommandError},
    turto_command,
    utils::turto_say,
};
use tracing::{Span, instrument};

/// How many played songs one page lists, so a page stays inside Discord's message limit.
const PAGE_SIZE: usize = 10;

/// How many pages the played songs take, at [`PAGE_SIZE`] a page.
pub fn page_len(total: usize) -> usize {
    total.div_ceil(PAGE_SIZE)
}

/// One page of the history as numbered lines, `page` counted from 1.
///
/// `entries` are newest first, so the page of 1 starts at the song that played last.
pub fn page_lines(entries: &[String], page: usize) -> Vec<String> {
    let start = (page.saturating_sub(1)) * PAGE_SIZE;

    entries
        .iter()
        .skip(start)
        .take(PAGE_SIZE)
        .enumerate()
        .map(|(index, title)| format!("{}. {title}", start + index + 1))
        .collect()
}

#[turto_command(
    short = "Show the songs this server played, newest first.",
    long = "Show the songs this server played in this session, the most recent one first, `page` ten a page. The history is what `/back` goes back through."
)]
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "history",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(page)
)]
pub async fn history(
    ctx: Context<'_>,
    #[description = "Which page to show, the most recent songs first"]
    #[min = 1]
    page: Option<usize>,
) -> Result<(), CommandError> {
    tracing::info!("invoked");

    let guild_id = ctx.guild_id().ok_or(CommandError::GuildOnly)?;

    // Build the reply under the guard and let it go before awaiting on Discord.
    let response = {
        let guild_data = ctx.data().guilds.entry(guild_id).or_default();

        if guild_data.history.is_empty() {
            None
        } else {
            let live_label = TurtoMessage::new(ctx, Live).to_string();
            let entries = guild_data
                .history
                .iter()
                .rev()
                .map(|item| {
                    if item.is_live() {
                        format!(
                            "{live_label} · {}",
                            crate::ytdl::live::live_name(item.title(), item.url())
                        )
                    } else {
                        item.title().unwrap_or_default().to_owned()
                    }
                })
                .collect::<Vec<_>>();

            let total_pages = page_len(entries.len());
            let asked = page.unwrap_or(1);

            Some(if asked > total_pages {
                TurtoMessage::new(ctx, InvalidPlaylistPage { total_pages }).to_string()
            } else {
                page_lines(&entries, asked).join("\n")
            })
        }
    };

    let Some(response) = response else {
        tracing::info!("nothing has been played yet");
        turto_say(ctx, NoHistory).await?;
        return Ok(());
    };

    tracing::info!("showing the play history");
    ctx.say(response).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{page_len, page_lines};

    fn entries(count: usize) -> Vec<String> {
        (0..count).map(|index| format!("song {index}")).collect()
    }

    /// Ten a page, and the last page is the short one.
    #[test]
    fn a_page_holds_ten_songs() {
        assert_eq!(page_len(0), 0);
        assert_eq!(page_len(1), 1);
        assert_eq!(page_len(10), 1);
        assert_eq!(page_len(11), 2);
        assert_eq!(page_len(25), 3);
    }

    /// The first page is the most recent songs, and every line is numbered from there.
    #[test]
    fn the_first_page_is_the_most_recent_songs() {
        let lines = page_lines(&entries(25), 1);

        assert_eq!(lines.len(), 10, "a page holds ten songs");
        assert_eq!(lines[0], "1. song 0", "the newest one is first");
        assert_eq!(lines[9], "10. song 9");
    }

    /// The last page is as short as what is left of it, and still numbered where it
    /// continues.
    #[test]
    fn the_last_page_is_short_and_numbered_on() {
        let lines = page_lines(&entries(25), 3);

        assert_eq!(lines.len(), 5, "only five songs are left");
        assert_eq!(lines[0], "21. song 20");
        assert_eq!(lines[4], "25. song 24");
    }

    /// A page past the end of the history is empty rather than a second page of the same
    /// songs.
    #[test]
    fn a_page_past_the_end_is_empty() {
        assert!(page_lines(&entries(11), 3).is_empty());
        assert!(page_lines(&[], 1).is_empty());
    }
}
