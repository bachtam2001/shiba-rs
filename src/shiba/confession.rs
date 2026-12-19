//! Anonymous confessions, ported from `cfs.py` in the Python Shiba.
//!
//! The prompts, the time limits and the confirmation lines are copied verbatim. Two
//! things work differently on purpose: only the author's own message is followed after
//! the post is made, and a file link with a query string still counts as an image.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use std::{collections::HashMap, time::Duration};

use crate::models::{alias::Context, error::CommandError};
use poise::CreateReply;
use serenity::all::{
    ChannelId, CreateAllowedMentions, CreateEmbed, CreateEmbedFooter, CreateMessage, EditMessage,
    Event, GuildId, Message, MessageId, Timestamp,
};
use serenity::collector::{self, MessageCollector};
use serenity::futures::StreamExt as _;
use tokio::time::timeout;
use tracing::warn;

use super::{delete_invocation, say};

/// How long the caller has to answer which server the confession is for.
const SERVER_WINDOW: Duration = Duration::from_secs(60);

/// How long the caller has to write the confession.
const WRITE_WINDOW: Duration = Duration::from_secs(120);

/// How long a post keeps following its author's message after each change.
const FOLLOW_WINDOW: Duration = Duration::from_secs(120);

/// The file kinds an image attachment can be, as the old bot listed them.
const IMAGE_KINDS: &[&str] = &["png", "jpeg", "jpg", "gif", "webp"];

/// What a confession is made of: the typed text, and the one file that came with it
/// as its name and its URL.
#[derive(Debug, PartialEq, Eq)]
pub struct Draft {
    pub text: String,
    pub attachment: Option<(String, String)>,
}

/// The post a confession is made of: an anonymous embed.
///
/// No author is ever set, so the confessions stay nameless.
pub fn confession_embed(draft: &Draft) -> CreateEmbed {
    let mut embed = CreateEmbed::new()
        .title("Anonymous Confession")
        .timestamp(Timestamp::now());

    if !draft.text.is_empty() {
        embed = embed.description(draft.text.clone());
    }

    match &draft.attachment {
        Some((_, url)) if is_image(url) => embed.image(url),
        Some((name, url)) => embed.field("Attachment", format!("[{name}]({url})"), false),
        None => embed,
    }
}

/// Whether a file link points at an image. Discord's attachment URLs carry `?ex=...`
/// and friends, so the query string is ignored.
fn is_image(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let path = path.to_lowercase();

    IMAGE_KINDS.iter().any(|kind| path.ends_with(kind))
}

/// Whether an event is about the message a confession came from.
pub fn is_same_message(original: MessageId, event: MessageId) -> bool {
    original == event
}

/// What a message carries, read the way the old bot read it.
fn draft_of(message: &Message) -> Draft {
    Draft {
        text: message.content.clone(),
        attachment: message
            .attachments
            .first()
            .map(|file| (file.filename.clone(), file.url.clone())),
    }
}

/// A change of the message a confession came from.
enum Change {
    Edited(Draft),
    Deleted,
}

/// The change an event carries, when it is the confession's own message. Any other
/// message an edit or a delete touches is left out.
///
/// An update counts as an edit only when it carries the text of the message: Discord also
/// sends an update for a message whose embeds resolved, with no content in it, and reposting
/// such an update as an edit would empty the post and count an edit that never happened.
fn change_of(event: &Event, source: MessageId, dm: ChannelId) -> Option<Change> {
    match event {
        Event::MessageUpdate(update)
            if update.channel_id == dm
                && is_same_message(source, update.id)
                && update.content.is_some() =>
        {
            Some(Change::Edited(Draft {
                text: update.content.clone().unwrap_or_default(),
                attachment: update
                    .attachments
                    .as_deref()
                    .and_then(|files| files.first())
                    .map(|file| (file.filename.clone(), file.url.clone())),
            }))
        }
        Event::MessageDelete(delete)
            if delete.channel_id == dm && is_same_message(source, delete.message_id) =>
        {
            Some(Change::Deleted)
        }
        Event::MessageDeleteBulk(bulk) if bulk.channel_id == dm && bulk.ids.contains(&source) => {
            Some(Change::Deleted)
        }
        _ => None,
    }
}

/// Which server of the list a typed answer picks, 1-based.
fn server_choice(typed: &str, count: usize) -> Option<usize> {
    let number = typed.parse::<usize>().ok()?;
    (1..=count).contains(&number).then_some(number)
}

/// Which server of the configured list a server's confession channel is taken from.
fn configured(
    confession_channels: &HashMap<GuildId, ChannelId>,
    guild: GuildId,
) -> Option<ChannelId> {
    confession_channels.get(&guild).copied()
}

/// The servers the caller is in and that have a confession channel, as (name, channel).
///
/// Membership is asked of the API and not read from the cache: without the
/// `GUILD_MEMBERS` intent the cache holds only the members the bot heard in a voice
/// channel, so every other member would look like a stranger.
async fn confession_servers(ctx: &Context<'_>) -> Vec<(String, ChannelId)> {
    let author = ctx.author().id;
    let channels = &ctx.data().config.shiba.confession_channels;

    let mut servers: Vec<(String, ChannelId)> = Vec::new();

    for guild in channels.keys() {
        if guild.member(ctx.http(), author).await.is_err() {
            continue;
        }

        // The channel this server posts its confessions to: the one on the list.
        let Some(channel) = configured(channels, *guild) else {
            continue;
        };

        let name = ctx
            .cache()
            .guild(*guild)
            .map(|guild| guild.name.clone())
            .unwrap_or_default();

        servers.push((name, channel));
    }

    servers.sort_by(|left, right| left.0.cmp(&right.0));
    servers
}

/// Post an anonymous confession, chosen by private message.
#[poise::command(prefix_command, aliases("cfs"), dm_only)]
pub async fn confession(ctx: Context<'_>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    let servers = confession_servers(&ctx).await;
    if servers.is_empty() {
        return say(
            ctx,
            "Chưa có server nào có channel confession mà bạn đang ở trong đó.",
        )
        .await;
    }

    let Some(chosen) = ask_server(ctx, &servers).await? else {
        return Ok(());
    };

    let (name, channel) = &servers[chosen];
    ctx.send(
        CreateReply::default()
            .embed(
                CreateEmbed::new()
                    .title(format!("Gửi tại : {name}"))
                    .description(format!(
                        "Gửi confession của bạn tại đây / hoặc gửi hình ảnh / up file ảnh ẩn danh tại <#{}>.",
                        channel.get()
                    ))
                    .footer(CreateEmbedFooter::new(
                        "Bạn có 2 phút để phản hồi - gửi \"cancel\" để huỷ",
                    )),
            )
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;

    let Some(source) = ask_confession(ctx).await? else {
        return Ok(());
    };

    let post = channel
        .send_message(
            ctx.http(),
            CreateMessage::new()
                .embed(confession_embed(&draft_of(&source)))
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await?;

    let confirmation = ctx
        .send(
            CreateReply::default()
                .content(format!(
                    "✅ Confession của bạn đã được thêm tại <#{}>!",
                    channel.get()
                ))
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await?
        .into_message()
        .await?;

    // What is followed is the author's own message, not the post the bot made of it.
    follow(ctx, post, confirmation, source).await;

    Ok(())
}

/// Ask which server the confession is for, one minute at a time. `None` when the caller
/// cancels or runs out of time; both are answered here.
async fn ask_server(
    ctx: Context<'_>,
    servers: &[(String, ChannelId)],
) -> Result<Option<usize>, CommandError> {
    let mut listing = String::from("**");
    for (number, (name, _)) in servers.iter().enumerate() {
        listing.push_str(&format!("{} - {name}\n\n", number + 1));
    }
    listing.push_str("**");

    ctx.send(
        CreateReply::default()
            .embed(
                CreateEmbed::new()
                    .title("Chọn Server")
                    .description(listing)
                    .footer(CreateEmbedFooter::new(
                        "Bạn có một phút để chọn - gửi \"cancel\" để huỷ đăng.",
                    )),
            )
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;

    let answers = MessageCollector::new(ctx)
        .author_id(ctx.author().id)
        .channel_id(ctx.channel_id())
        .timeout(SERVER_WINDOW)
        .stream();

    let mut answers = answers;
    let mut chosen = None;

    while let Some(answer) = answers.next().await {
        let typed = answer.content.trim();

        if typed.eq_ignore_ascii_case("cancel") {
            say(ctx, "✅ Đã huỷ").await?;
            return Ok(None);
        }

        // Anything else is not an answer, and the minute keeps running.
        if let Some(number) = server_choice(typed, servers.len()) {
            chosen = Some(number);
            break;
        }
    }

    match chosen {
        Some(number) => Ok(Some(number)),
        None => {
            say(
                ctx,
                "⏳ Đã hết thời gian chọn server. Vui lòng gửi lại confession.",
            )
            .await?;
            Ok(None)
        }
    }
}

/// Wait for the confession itself, two minutes at a time. `None` when the caller
/// cancels or runs out of time; both are answered here.
async fn ask_confession(ctx: Context<'_>) -> Result<Option<Message>, CommandError> {
    let mut answers = MessageCollector::new(ctx)
        .author_id(ctx.author().id)
        .channel_id(ctx.channel_id())
        .timeout(WRITE_WINDOW)
        .stream();

    match answers.next().await {
        Some(answer) if answer.content.trim().eq_ignore_ascii_case("cancel") => {
            say(ctx, "✅ Đã huỷ").await?;
            Ok(None)
        }
        Some(answer) => Ok(Some(answer)),
        None => {
            say(ctx, "⏳ Bạn đã hết thời gian. Vui lòng gửi lại confession.").await?;
            Ok(None)
        }
    }
}

/// Follow the author's own message: every change updates the post or removes it, and
/// each change starts a fresh window. Nothing is logged with the text or the author.
///
/// `source` is the message the confession came from, in the author's private channel, and
/// is what the changes are matched against -- the post is the bot's own message and is only
/// ever edited here.
async fn follow(ctx: Context<'_>, mut post: Message, mut confirmation: Message, source: Message) {
    let dm = source.channel_id;
    let source = source.id;

    let changes = collector::collect(&ctx.serenity_context().shard, move |event| {
        change_of(event, source, dm)
    });

    let mut changes = changes;
    let mut edits = 0;

    loop {
        // Quiet for a whole window: the confession stays as it is.
        let change = match timeout(FOLLOW_WINDOW, changes.next()).await {
            Ok(Some(change)) => change,
            _ => return,
        };

        // The notice names the server channel the confession was posted to, not the DM.
        let place = format!("<#{}>", post.channel_id.get());
        let id = post.id.get();

        match change {
            Change::Edited(draft) => {
                edits += 1;
                if let Err(error) = post
                    .edit(
                        ctx.http(),
                        EditMessage::new().embed(confession_embed(&draft)),
                    )
                    .await
                {
                    warn!(error = ?error, "an edited confession was not reposted");
                }

                let notice =
                    format!("✅ Confession với id `{id}` tại {place} đã chỉnh sửa ({edits}) lần.");
                if let Err(error) = confirmation
                    .edit(ctx.http(), EditMessage::new().content(notice))
                    .await
                {
                    warn!(error = ?error, "the edit count was not posted");
                }
            }
            Change::Deleted => {
                let notice = format!("✅ Confession với mã `{id}` tại {place} đã bị xoá.");
                if let Err(error) = post.delete(ctx.http()).await {
                    warn!(error = ?error, "the removed confession was not taken down");
                }
                if let Err(error) = confirmation
                    .edit(ctx.http(), EditMessage::new().content(notice))
                    .await
                {
                    warn!(error = ?error, "the removal was not posted");
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use serenity::all::MessageUpdateEvent;

    /// An update event as Discord sends it: only what the test cares about is set.
    fn update(id: u64, channel: u64, content: Option<&str>) -> Event {
        let mut body = serde_json::json!({
            "id": id.to_string(),
            "channel_id": channel.to_string(),
        });

        if let Some(content) = content {
            body["content"] = Value::String(content.to_owned());
        }

        Event::MessageUpdate(
            serde_json::from_value::<MessageUpdateEvent>(body).expect("the update is JSON"),
        )
    }

    fn delete(id: u64, channel: u64) -> Event {
        let body = serde_json::json!({
            "id": id.to_string(),
            "channel_id": channel.to_string(),
        });

        Event::MessageDelete(
            serde_json::from_value::<serenity::all::MessageDeleteEvent>(body)
                .expect("the delete is JSON"),
        )
    }

    /// The confessions are followed in the author's private channel, so a change has to
    /// come from there and from that message: the post the bot made is a different id in a
    /// different channel, and its own updates are not edits of the confession.
    #[test]
    fn only_the_authors_own_message_in_the_private_channel_is_followed() {
        let dm = ChannelId::new(447_040_511_681_757_184);
        let post = ChannelId::new(1);
        let source = MessageId::new(447_040_511_681_757_184);
        let bot_post = MessageId::new(999_999_999_999_999_999);

        let edited = change_of(&update(source.get(), dm.get(), Some("sửa rồi")), source, dm);

        assert!(
            matches!(edited, Some(Change::Edited(_))),
            "the author edited their own message"
        );

        // A resolution of the embeds carries no content, so it is not an edit.
        assert!(
            change_of(&update(source.get(), dm.get(), None), source, dm).is_none(),
            "an update without content is not an edit"
        );

        // The post the bot made is a message of its own in the confession channel.
        assert!(
            change_of(&update(bot_post.get(), post.get(), Some("sửa")), source, dm).is_none(),
            "an edit of the bot's own post is not an edit of the confession"
        );

        assert!(
            matches!(
                change_of(&delete(source.get(), dm.get()), source, dm),
                Some(Change::Deleted)
            ),
            "the author deleted their own message"
        );

        assert!(
            change_of(&delete(bot_post.get(), post.get()), source, dm).is_none(),
            "a delete of the bot's post is left out"
        );
    }

    /// Only the servers of the configured list are offered, with their own channel.
    #[test]
    fn a_confession_is_posted_to_the_channel_configured_for_its_server() {
        let here = GuildId::new(100);
        let other = GuildId::new(200);
        let channels = HashMap::from([(here, ChannelId::new(10)), (other, ChannelId::new(20))]);

        assert_eq!(configured(&channels, here), Some(ChannelId::new(10)));
        assert_eq!(configured(&channels, other), Some(ChannelId::new(20)));
        assert_eq!(
            configured(&channels, GuildId::new(300)),
            None,
            "a server without a confession channel is not offered"
        );
        assert_eq!(configured(&HashMap::new(), here), None);
    }

    fn embed_of(draft: Draft) -> Value {
        serde_json::to_value(confession_embed(&draft)).expect("the embed is JSON")
    }

    #[test]
    fn a_text_confession_is_an_embed_without_an_author() {
        let body = embed_of(Draft {
            text: "buồn quá đi mất".to_owned(),
            attachment: None,
        });

        assert_eq!(body["title"], "Anonymous Confession");
        assert_eq!(body["description"], "buồn quá đi mất");
        assert!(body.get("image").is_none());
        assert!(body.get("fields").is_none());
        assert!(body.get("author").is_none(), "the embed names an author");
    }

    #[test]
    fn an_image_confession_is_posted_even_with_only_a_link() {
        let url = "https://cdn.discordapp.com/attachments/1/2/hinh.png?ex=1&is=2&hm=3";
        let body = embed_of(Draft {
            text: String::new(),
            attachment: Some(("hinh.png".to_owned(), url.to_owned())),
        });

        assert_eq!(body["image"]["url"], url);
        assert!(
            body.get("description").is_none(),
            "an empty text is not described"
        );
        assert!(body.get("fields").is_none());
        assert!(body.get("author").is_none(), "the embed names an author");
    }

    #[test]
    fn another_file_is_shown_as_an_attachment() {
        let url = "https://cdn.discordapp.com/attachments/1/2/ghichu.txt";
        let body = embed_of(Draft {
            text: String::new(),
            attachment: Some(("ghichu.txt".to_owned(), url.to_owned())),
        });

        let fields = body["fields"].as_array().expect("the file is a field");
        assert_eq!(fields[0]["name"], "Attachment");
        assert_eq!(fields[0]["value"], format!("[ghichu.txt]({url})"));
        assert!(body.get("author").is_none(), "the embed names an author");
    }

    #[test]
    fn only_the_confessions_own_message_is_followed() {
        let own = MessageId::new(447_040_511_681_757_184);

        assert!(is_same_message(
            own,
            MessageId::new(447_040_511_681_757_184)
        ));
        assert!(
            !is_same_message(own, MessageId::new(1)),
            "another message counts"
        );
        assert!(!is_same_message(MessageId::new(123), MessageId::new(124)));
    }

    #[test]
    fn a_number_outside_the_list_is_not_a_choice() {
        assert_eq!(server_choice("1", 3), Some(1));
        assert_eq!(server_choice(" 3 ", 3), None);
        assert_eq!(server_choice("3", 3), Some(3));
        assert_eq!(server_choice("4", 3), None);
        assert_eq!(server_choice("0", 3), None);
        assert_eq!(server_choice("abc", 3), None);
    }
}
