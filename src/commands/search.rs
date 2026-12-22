//! `/search <text> [type]`: five results, one button per result, and the result the caller
//! presses is queued through the normal path ([`crate::utils::queue::enqueue`]), so a
//! playlist pick queues the whole playlist and a live result still needs ffmpeg.
//!
//! Songs are searched with yt-dlp's own `ytsearch` syntax; playlists with the YouTube
//! results page and its playlists filter (`sp=EgIQAw%3D%3D`), which yt-dlp knows how to
//! read. Both go through the sidecar, flat, five entries.
// poise's `#[rest]` parser expands to code rustc calls unreachable, outside the fn.
#![allow(unreachable_code)]

use crate::{
    models::{alias::Command, alias::Context, error::CommandError},
    shiba,
    utils::{misc::ToEmoji, queue::QueueType, queue::enqueue},
    ytdl::{YouTubeDlError, sidecar},
};
use poise::{CreateReply, ReplyHandle};
use serde_json::Value;
use serenity::{
    all::{CreateAllowedMentions, CreateButton, CreateEmbed, CreateEmbedFooter},
    builder::{CreateActionRow, CreateInteractionResponse},
    collector::ComponentInteractionCollector,
};
use std::time::Duration;
use tracing::{Span, instrument};

/// How many results are listed on a page, and how many buttons go with them.
const RESULTS: u32 = 5;

/// How long the buttons stay before they are switched off.
const PICK_TIMEOUT: Duration = Duration::from_secs(60);

/// The YouTube results page, which yt-dlp reads as a playlist search.
const RESULTS_URL: &str = "https://www.youtube.com/results";

/// The results page filter that keeps playlists only, written the way YouTube spells it.
const PLAYLISTS_FILTER: &str = "EgIQAw%3D%3D";

/// What is looked for: songs by name, or playlists by name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchKind {
    /// `ytsearch5:<text>`, the songs.
    Song,
    /// The results page with [`PLAYLISTS_FILTER`], the playlists.
    Playlist,
}

/// One line of the list: what the result is called, who owns it, and where it plays from.
#[derive(Debug)]
pub(super) struct SearchResult {
    /// The title the search answered with, or the link when there is none.
    pub title: String,
    /// The video or playlist link, which is what gets queued.
    pub url: String,
    /// The uploader, or the channel that owns the playlist.
    pub owner: Option<String>,
}

/// `/search` with nothing typed, and with only the type word: what it takes. The prefix is
/// the server's own.
fn usage_with(prefix: &str) -> String {
    format!(
        "Tìm bài: `{prefix}search <tên bài>`, hay `{prefix}search <tên playlist> playlist`. Năm kết quả hiện ra kèm nút 1-5, bấm số để xếp vào hàng đợi."
    )
}

/// The search answered with nothing.
const NOTHING_FOUND: &str = "Không tìm thấy gì cho chữ đó <:pepe_suicide:758735705882361887>";

/// Nobody pressed a button before the time was up.
const TIME_UP: &str = "Hết 60 giây không ai bấm, nên mấy nút đã tắt đi.";

/// `typed` as `(text, kind)`: `playlist` as the last word asks for playlists, and anything
/// else leaves the whole text as a song search, so a word inside it is not eaten.
fn split_query(typed: &str) -> (String, SearchKind) {
    let mut words = typed.split_whitespace().collect::<Vec<_>>();

    if words
        .last()
        .is_some_and(|word| word.eq_ignore_ascii_case("playlist"))
    {
        words.pop();
        return (words.join(" "), SearchKind::Playlist);
    }

    (typed.to_owned(), SearchKind::Song)
}

/// Where the sidecar is asked for the results of `text`.
fn search_url(text: &str, kind: SearchKind) -> String {
    match kind {
        SearchKind::Song => format!("ytsearch{RESULTS}:{text}"),
        SearchKind::Playlist => {
            // The search text is form-encoded, and the filter is appended as written.
            let query: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();

            format!("{RESULTS_URL}?search_query={query}&sp={PLAYLISTS_FILTER}")
        }
    }
}

/// The results of a flat yt-dlp answer, in the order it ranked them.
///
/// yt-dlp answers a flat listing with an `entries` list, and a single video with the info
/// dict itself.
fn results(info: &Value) -> Vec<SearchResult> {
    let entries = match info.get("entries").and_then(Value::as_array) {
        Some(entries) => entries.iter().collect::<Vec<_>>(),
        None => vec![info],
    };

    entries
        .iter()
        .filter_map(|entry| result_of(entry))
        .collect()
}

fn result_of(entry: &Value) -> Option<SearchResult> {
    let url = entry
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| !url.is_empty())?
        .to_owned();

    let title = entry
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or(&url)
        .to_owned();

    // A flat video entry names its uploader and a playlist entry its channel.
    let owner = ["uploader", "channel"]
        .iter()
        .filter_map(|field| entry.get(*field).and_then(Value::as_str))
        .map(str::trim)
        .find(|owner| !owner.is_empty())
        .map(str::to_owned);

    Some(SearchResult { title, url, owner })
}

/// What the search answers with: what was looked for and every result, numbered the way the
/// buttons are. Cut to what a message may carry, since the caller's text is in it.
fn listing(text: &str, found: &[SearchResult]) -> String {
    let mut lines = vec![format!("Kết quả cho “{text}” — bấm số để nghe:")];

    for (index, result) in found.iter().enumerate() {
        match &result.owner {
            Some(owner) => lines.push(format!("{}. {} — {}", index + 1, result.title, owner)),
            None => lines.push(format!("{}. {}", index + 1, result.title)),
        }
    }

    shiba::text::clip(&lines.join("\n"))
}

/// One button per result, labelled the way the listing numbers them. Every button is off
/// once something was picked, or once the time is up.
fn pick_buttons(custom_id: &str, count: usize, disabled: bool) -> Vec<CreateButton> {
    (1..=count)
        .map(|number| {
            CreateButton::new(format!("{custom_id}-{number}"))
                .label(number.to_emoji())
                .disabled(disabled)
        })
        .collect()
}

/// The buttons as one row.
fn pick_row(custom_id: &str, count: usize, disabled: bool) -> CreateActionRow {
    CreateActionRow::Buttons(pick_buttons(custom_id, count, disabled))
}

/// How many pages `found` takes.
fn page_count(found: &[SearchResult]) -> usize {
    found.len().div_ceil(RESULTS as usize)
}

/// The results on `page`, which counts from 0.
fn page_of(found: &[SearchResult], page: usize) -> &[SearchResult] {
    found.chunks(RESULTS as usize).nth(page).unwrap_or_default()
}

/// The ◀ ▶ row, each one off at its own end of the list.
fn page_buttons(custom_id: &str, page: usize, pages: usize, disabled: bool) -> Vec<CreateButton> {
    vec![
        CreateButton::new(format!("{custom_id}-prev"))
            .label("◀")
            .disabled(disabled || page == 0),
        CreateButton::new(format!("{custom_id}-next"))
            .label("▶")
            .disabled(disabled || page + 1 >= pages),
    ]
}

/// The page a pressed ◀ or ▶ leads to, or `None` for any other press.
fn turned_page(custom_id: &str, pressed: &str, page: usize, pages: usize) -> Option<usize> {
    match pressed.strip_prefix(custom_id)? {
        "-prev" => page.checked_sub(1),
        "-next" => Some(page + 1).filter(|next| *next < pages),
        _ => None,
    }
}

/// The whole message for `page`. An edit replaces the embed too, so every edit sends it.
fn page_reply(
    text: &str,
    found: &[SearchResult],
    page: usize,
    custom_id: &str,
    disabled: bool,
) -> CreateReply {
    let shown = page_of(found, page);
    let pages = page_count(found);
    let mut embed = CreateEmbed::new().description(listing(text, shown));
    let mut rows = vec![pick_row(custom_id, shown.len(), disabled)];

    if pages > 1 {
        embed = embed.footer(CreateEmbedFooter::new(format!(
            "Trang {}/{pages} · hiện {} kết quả · bấm ◀ ▶ để xem thêm, hoặc gõ tên cụ thể hơn",
            page + 1,
            found.len()
        )));
        rows.push(CreateActionRow::Buttons(page_buttons(
            custom_id, page, pages, disabled,
        )));
    }

    CreateReply::default()
        .embed(embed)
        .components(rows)
        // The search text is the caller's own, so nobody is pinged.
        .allowed_mentions(CreateAllowedMentions::new())
}

/// Which result a pressed button stands for, or `None` for any press that is not one of
/// ours.
fn picked_index(custom_id: &str, pressed: &str, count: usize) -> Option<usize> {
    let number = pressed
        .strip_prefix(&format!("{custom_id}-"))?
        .parse::<usize>()
        .ok()?;

    (1..=count).contains(&number).then_some(number)
}

/// List the results of `text` and queue the one the caller presses.
#[poise::command(slash_command, prefix_command, guild_only)]
#[instrument(
    name = "search",
    skip_all,
    parent = ctx.invocation_data::<Span>().await.as_deref().unwrap_or(&Span::none())
    fields(rest)
)]
pub async fn search(
    ctx: Context<'_>,
    #[description = "Chữ cần tìm, hoặc `<tên playlist> playlist` để tìm playlist"]
    #[rest]
    rest: Option<String>,
) -> Result<(), CommandError> {
    let usage = usage_with(&ctx.data().config.shiba.prefix);

    let Some(typed) = rest
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return shiba::say(ctx, &usage).await;
    };

    let (text, kind) = split_query(typed);
    if text.is_empty() {
        return shiba::say(ctx, &usage).await;
    }

    // The search goes through the sidecar, which takes seconds, so the reply is deferred.
    ctx.defer().await?;

    let info = sidecar::extract_flat_first(&search_url(&text, kind), RESULTS)
        .await
        .map_err(YouTubeDlError::from)?;

    let found = results(&info);
    if found.is_empty() {
        return shiba::say(ctx, NOTHING_FOUND).await;
    }

    let Some(chosen) = choose(ctx, &text, &found).await? else {
        return Ok(());
    };

    // A song plays at once when nothing is playing, like `/play`; a playlist is queued
    // whole, which only the queueing path does.
    match kind {
        SearchKind::Song => match crate::commands::play::voice_call(ctx).await? {
            Some(call) => crate::commands::play::start_or_queue(ctx, call, &chosen.url).await,
            None => Ok(()),
        },
        SearchKind::Playlist => enqueue(ctx, chosen.url.clone(), QueueType::Back).await,
    }
}

/// List `found` a page at a time with a button each, and return the one the caller presses. `None` once the
/// time is up, which is already said. Shared by `/search` and `/radio`.
pub(super) async fn choose<'a>(
    ctx: Context<'_>,
    text: &str,
    found: &'a [SearchResult],
) -> Result<Option<&'a SearchResult>, CommandError> {
    let custom_id = ctx.id().to_string();

    let message = ctx
        .send(page_reply(text, found, 0, &custom_id, false))
        .await?;

    pick(ctx, message, &custom_id, text, found).await
}

/// Wait for the caller to press one of the buttons, and return what they pressed.
///
/// Only the caller's press counts: anyone else's is acknowledged and let go, so their button
/// does not sit there failing. When the time is up every button is switched off.
async fn pick<'a>(
    ctx: Context<'_>,
    message: ReplyHandle<'_>,
    custom_id: &str,
    text: &str,
    found: &'a [SearchResult],
) -> Result<Option<&'a SearchResult>, CommandError> {
    let caller = ctx.author().id;
    let mut until = tokio::time::Instant::now() + PICK_TIMEOUT;
    let mut page = 0;

    loop {
        // One collector per press, so the 60 s is always measured from the search or
        // the last page turned.
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            break;
        }

        let custom_id_owned = custom_id.to_owned();
        let press = ComponentInteractionCollector::new(ctx)
            .channel_id(ctx.channel_id())
            .timeout(left)
            .filter(move |press| press.data.custom_id.starts_with(&custom_id_owned))
            .await;

        let Some(press) = press else {
            break;
        };

        if press.user.id != caller {
            press
                .create_response(ctx, CreateInteractionResponse::Acknowledge)
                .await?;
            continue;
        }

        if let Some(turned) = turned_page(custom_id, &press.data.custom_id, page, page_count(found))
        {
            page = turned;
            until = tokio::time::Instant::now() + PICK_TIMEOUT;
            press
                .create_response(ctx, CreateInteractionResponse::Acknowledge)
                .await?;
            message
                .edit(ctx, page_reply(text, found, page, custom_id, false))
                .await?;
            continue;
        }

        let shown = page_of(found, page);
        let Some(index) = picked_index(custom_id, &press.data.custom_id, shown.len()) else {
            press
                .create_response(ctx, CreateInteractionResponse::Acknowledge)
                .await?;
            continue;
        };

        // The buttons go off before the queueing, which answers on its own.
        message
            .edit(ctx, page_reply(text, found, page, custom_id, true))
            .await?;
        press
            .create_response(ctx, CreateInteractionResponse::Acknowledge)
            .await?;

        return Ok(Some(&shown[index - 1]));
    }

    message
        .edit(ctx, page_reply(text, found, page, custom_id, true))
        .await?;

    shiba::say(ctx, TIME_UP).await?;
    Ok(None)
}

/// `/search` as it is registered. It is not in the `#[turto_command]` registry, so its
/// description is set here, the way [`crate::commands::collection::command`] does it.
pub fn command() -> Command {
    let mut command = search();
    command.description =
        Some("Tìm bài hay playlist YouTube, rồi bấm số để xếp một kết quả vào hàng đợi".to_owned());

    command
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name the prefix parser and the slash registration dispatch on carries a
    /// description, so the command is not listed bare.
    #[test]
    fn the_command_is_described() {
        let command = super::command();

        assert_eq!(command.name, "search");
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

    /// A built button as the JSON Discord gets, which is what the tests read.
    fn buttons_of(buttons: &[CreateButton]) -> Vec<serde_json::Value> {
        buttons
            .iter()
            .map(|button| serde_json::to_value(button).expect("a button is JSON"))
            .collect()
    }

    /// `ytsearch5:<text>` asked of the sidecar, saved as it came.
    const SONGS: &str = include_str!("../../tests/fixtures/search_songs.json");

    /// The YouTube results page with the playlist filter, asked of the sidecar flat.
    const PLAYLISTS: &str = include_str!("../../tests/fixtures/search_playlists.json");

    /// A song search goes to the sidecar's own search syntax, five results.
    #[test]
    fn a_song_search_asks_for_five_results() {
        assert_eq!(
            search_url("đừng vau", SearchKind::Song),
            "ytsearch5:đừng vau"
        );
    }

    /// A playlist search goes to the results page with the playlists filter switched on:
    /// the search text is form-encoded and the filter keeps the `=` signs escaped.
    #[test]
    fn a_playlist_search_uses_the_playlists_filter() {
        assert_eq!(
            search_url("đừng vau", SearchKind::Playlist),
            "https://www.youtube.com/results?search_query=%C4%91%E1%BB%ABng+vau&sp=EgIQAw%3D%3D"
        );
    }

    /// `playlist` as the last word asks for playlists; anything else leaves the text alone.
    #[test]
    fn a_type_word_at_the_end_picks_playlists() {
        assert_eq!(
            split_query("đừng vau"),
            ("đừng vau".to_owned(), SearchKind::Song)
        );
        assert_eq!(
            split_query("đừng vau playlist"),
            ("đừng vau".to_owned(), SearchKind::Playlist)
        );
        assert_eq!(
            split_query("ĐEN VAU PLAYLIST"),
            ("ĐEN VAU".to_owned(), SearchKind::Playlist)
        );
        // A word inside the search text is part of the search.
        assert_eq!(
            split_query("nhung bai rap playlist hay"),
            ("nhung bai rap playlist hay".to_owned(), SearchKind::Song)
        );
        // Nothing but the type word leaves no text to search for.
        assert_eq!(
            split_query("playlist"),
            ("".to_owned(), SearchKind::Playlist)
        );
    }

    /// The songs come back with the name and the link, in the order the search ranked them.
    #[test]
    fn the_song_results_are_the_five_lines_of_the_answer() {
        let info: serde_json::Value =
            serde_json::from_str(SONGS).expect("the fixture is the answer");

        let found = results(&info);

        assert_eq!(found.len(), 5);
        assert_eq!(
            found[0].title,
            "KARAOKE TONE NỮ CÓ BÈ | ĐỪNG ĐÓNG VAI NẠN NHÂN - WENDY THẢO X V2T MEDIA"
        );
        assert_eq!(found[0].url, "https://www.youtube.com/watch?v=lfjgd4VjsPo");
        assert_eq!(found[0].owner.as_deref(), Some("Wendy Thảo"));
    }

    /// Playlist results carry the playlist link, and the channel that owns it.
    #[test]
    fn the_playlist_results_are_playlists() {
        let info: serde_json::Value =
            serde_json::from_str(PLAYLISTS).expect("the fixture is the answer");

        let found = results(&info);

        assert_eq!(found.len(), 5);
        assert_eq!(found[0].title, "Những bài Rap hay nhất của Đen Vâu");
        assert_eq!(
            found[0].url,
            "https://www.youtube.com/playlist?list=PLH_v4r_pvudX7lUzePWA7we1l3ANe9NW1"
        );
        assert_eq!(found[0].owner.as_deref(), Some("Đen Vâu Official"));
    }

    /// One video answered on its own is still a result.
    #[test]
    fn an_answer_without_a_list_is_one_result() {
        let info = serde_json::json!({
            "title": "Một bài", "url": "https://www.youtube.com/watch?v=x", "uploader": "Ai đó"
        });

        let found = results(&info);

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "Một bài");
        assert_eq!(found[0].owner.as_deref(), Some("Ai đó"));
    }

    /// The listing is five numbered lines, and the text the caller typed is cut to what a
    /// message may carry.
    #[test]
    fn the_listing_numbers_every_result() {
        let found = vec![
            SearchResult {
                title: "Một bài".to_owned(),
                url: "u1".to_owned(),
                owner: Some("A".to_owned()),
            },
            SearchResult {
                title: "Bài hai".to_owned(),
                url: "u2".to_owned(),
                owner: None,
            },
        ];

        let lines = listing("đừng vau", &found);

        assert_eq!(
            lines,
            "Kết quả cho “đừng vau” — bấm số để nghe:\n\
             1. Một bài — A\n\
             2. Bài hai"
        );

        let long = "x".repeat(3000);
        assert!(
            listing(&long, &found).chars().count() <= 2000,
            "the typed text is cut"
        );
    }

    /// One button per result, numbered as the listing is, and all of them off once a pick
    /// has been made or the time is up.
    #[test]
    fn every_result_has_a_button() {
        let live = buttons_of(&pick_buttons("abc", 5, false));

        assert_eq!(live.len(), 5);
        assert_eq!(live[0]["custom_id"], serde_json::json!("abc-1"));
        assert_eq!(live[4]["custom_id"], serde_json::json!("abc-5"));
        assert_eq!(live[0]["label"], serde_json::json!("1️⃣"));
        assert!(
            live.iter()
                .all(|button| button["disabled"] == serde_json::json!(false)),
            "the buttons are on"
        );

        let picked = buttons_of(&pick_buttons("abc", 5, true));

        assert!(
            picked
                .iter()
                .all(|button| button["disabled"] == serde_json::json!(true)),
            "every button is off"
        );
    }

    /// The button the caller pressed names the result it stands for.
    #[test]
    fn a_button_names_its_result() {
        assert_eq!(picked_index("abc", "abc-3", 5), Some(3));
        assert_eq!(picked_index("abc", "abc-5", 5), Some(5));
        assert_eq!(picked_index("abc", "abc-0", 5), None);
        assert_eq!(picked_index("abc", "abc-6", 5), None);
        assert_eq!(picked_index("abc", "other-3", 5), None);
    }

    /// Twelve results are three pages, the last one short, and ◀ ▶ stop at the ends.
    #[test]
    fn a_long_list_is_paged() {
        let found: Vec<SearchResult> = (1..=12)
            .map(|number| SearchResult {
                title: format!("Đài {number}"),
                url: format!("u{number}"),
                owner: None,
            })
            .collect();

        assert_eq!(page_count(&found), 3);
        assert_eq!(page_of(&found, 1)[0].url, "u6");
        assert_eq!(page_of(&found, 2).len(), 2);

        assert_eq!(turned_page("abc", "abc-next", 0, 3), Some(1));
        assert_eq!(turned_page("abc", "abc-next", 2, 3), None);
        assert_eq!(turned_page("abc", "abc-prev", 1, 3), Some(0));
        assert_eq!(turned_page("abc", "abc-prev", 0, 3), None);
        assert_eq!(turned_page("abc", "abc-3", 1, 3), None);

        let first = page_reply("vov", &found, 0, "abc", false);
        assert_eq!(first.components.map(|rows| rows.len()), Some(2));
        let footer = serde_json::to_value(&first.embeds[0]).expect("an embed is JSON");
        assert!(
            footer["footer"]["text"]
                .as_str()
                .is_some_and(|note| note.starts_with("Trang 1/3 · hiện 12 kết quả")),
            "the note says where the caller is: {footer}"
        );

        // One page needs no ◀ ▶ and no note.
        let single = page_reply("vov", &found[..5], 0, "abc", false);
        assert_eq!(single.components.map(|rows| rows.len()), Some(1));
    }
}
