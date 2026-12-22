//! Shiba's own commands: `>help`, `>delete` and `>createvote`, and the command log.
//!
//! The replies are copied verbatim from `default.py`. The limits, the vote emoji
//! reading and the log filter are pure functions, so they are tested without Discord.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use std::sync::LazyLock;

use crate::models::{alias::Command, alias::Context, error::CommandError};
use poise::CreateReply;
use regex::Regex;
use serenity::all::{
    Colour, CreateAllowedMentions, CreateEmbed, CreateEmbedAuthor, CreateMessage, EmojiId,
    GetMessages, MessageId, ReactionType,
};
use tracing::warn;

use super::{delete_invocation, say, text};

/// How many messages `>delete` seals away when nothing is typed.
pub const PURGE_DEFAULT: u8 = 5;

/// How many messages `>delete` may take away at the most.
pub const PURGE_MAX: u8 = 100;

/// The custom emoji of a reaction, `<a?:name:id>`.
static CUSTOM_EMOJI: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<a?:(\w+):(\d+)>").expect("a valid custom emoji pattern"));

/// The number of messages to seal away: the typed one, [`PURGE_DEFAULT`] when nothing
/// is typed, `None` when the argument cannot be used and everything goes.
pub fn purge_count(input: Option<&str>) -> Option<u8> {
    let typed = input.map(str::trim).filter(|typed| !typed.is_empty());
    let Some(typed) = typed else {
        return Some(PURGE_DEFAULT);
    };

    let count = typed.parse::<u64>().ok()?;
    if count < 1 || count > u64::from(PURGE_MAX) {
        return None;
    }
    Some(count as u8)
}

/// Every emoji a vote is made of: the custom ones of each line, then the plain emoji
/// typed next to the text, in order.
pub fn vote_emojis(text: &str) -> Vec<ReactionType> {
    text.lines().flat_map(line_emojis).collect()
}

/// The emojis of one line, custom ones first.
fn line_emojis(line: &str) -> Vec<ReactionType> {
    let mut emojis: Vec<ReactionType> = Vec::new();

    // The line with every custom emoji taken out, so the plain ones can be looked for.
    let mut plain_from = String::with_capacity(line.len());
    let mut cursor = 0;

    // Borrowed through a local, so the lazy pattern is locked once.
    let pattern = &CUSTOM_EMOJI;
    for captures in pattern.captures_iter(line) {
        let whole = captures.get(0).expect("the pattern always matches a span");
        let id = captures[2].parse::<u64>().ok().filter(|id| *id != 0);
        let Some(id) = id else { continue };

        emojis.push(ReactionType::Custom {
            animated: whole.as_str().starts_with("<a:"),
            id: EmojiId::new(id),
            name: Some(captures[1].to_owned()),
        });

        plain_from.push_str(&line[cursor..whole.start()]);
        plain_from.push(' ');
        cursor = whole.end();
    }
    plain_from.push_str(&line[cursor..]);

    emojis.extend(
        plain_from
            .split_whitespace()
            .filter(|word| is_plain_emoji(word))
            .map(|emoji| ReactionType::Unicode(emoji.to_owned())),
    );

    emojis
}

/// Whether a word typed on its own is an emoji rather than a word.
fn is_plain_emoji(word: &str) -> bool {
    !word.is_empty()
        && word.chars().all(|character| !character.is_alphanumeric())
        && !word.is_ascii()
}

/// Whether a command belongs in the log channel. A confession is never logged, in
/// Discord or in the log file, so its text cannot leak there.
pub fn should_log(command_name: &str) -> bool {
    !matches!(command_name.to_lowercase().as_str(), "confession" | "cfs")
}

/// `text` with each `>` that starts a command name (a `>` followed by a letter)
/// replaced by `prefix`. A `>` that closes a custom emoji is never followed by a letter.
fn with_prefix(text: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '>' && chars.peek().is_some_and(|n| n.is_ascii_alphabetic()) {
            out.push_str(prefix);
        } else {
            out.push(c);
        }
    }
    out
}

/// The overview's fields, title and text, with every command written after a `>`.
/// `>help <command>` quotes its lines for a command that has no help text of its own.
const OVERVIEW: &[(&str, &str)] = &[
    (
        "Về bot",
        "Tác giả: Bạch Ngọc Minh Tâm và Nguyễn Minh Trí \n Một bot đơn giản để phục vụ server cho nhóm bạn của tác giả.",
    ),
    (
        "Nhạc",
        ">p {link Youtube hay tên bài} phát nhạc và xếp hàng đợi (>play) \n >pause, >resume, >stop, >s (vote skip), >skipto {số}, >back, >replay \n >seek {thời điểm}, >fw / >bw {số giây}, >volume {0-100} \n >now xem bài đang phát, >next bài kế tiếp, >history, >grab, >lyrics \n >search {tên bài} chọn 1 trong 5 kết quả \n >summon gọi vào voice, >disconnect cho rời voice",
    ),
    (
        "Hàng đợi",
        ">q xem hàng đợi, >insert {bài} thêm lên đầu \n >remove {số}, >undo (xoá bài cuối), >clear, >move, >swap, >shuffle, >reverse, >loop \n >rmdupes (bài trùng), >rmabsent (bài của người đã rời voice), >rmuser {@người}",
    ),
    (
        "Tự động, radio, hiệu ứng",
        ">autoplay bật/tắt tự phát bài tiếp theo \n >autoleave bật/tắt tự rời voice (24/7) \n >radio {tên đài} nghe radio, vd \" >radio vov \" \n >filter {bassboost | nightcore | 8d | speed | pitch | ...}, >filter off, >filters xem đang bật gì",
    ),
    (
        "Playlist đã lưu",
        ">pl save {tên} lưu bài đang phát và hàng đợi, >pl add {tên} thêm bài đang phát \n >pl load {tên} [@người] [shuffle], >pl list [@người], >pl show {tên} \n >pl delete {tên}, >pl rename {cũ} {mới} (>pl = >collection)",
    ),
    (
        "Đoán bài hát",
        ">guess [số lượt] [link playlist | thể loại | chữ tìm kiếm] bắt đầu (>gts) \n >gskip vote bỏ bài, >guess stop hoặc >stopguess để dừng \n >guess genre add/remove/list quản lý thể loại của server",
    ),
    (
        "Thống kê",
        ">me xem bạn hay nghe gì, >top [week | month | all] bài phát nhiều nhất, >lb bảng điểm đoán bài",
    ),
    (
        "Random",
        ">roll / >rollroom [số giây 5-90] roll người trong voice, mặc định 5s \n >listroom xem channel đang chơi \n >remainTurn [ít nhất] [nhiều nhất] số lượt chơi còn lại, 1-20 \n >choose {lựa chọn, ngăn cách bởi dấu phẩy} chọn ngẫu nhiên",
    ),
    (
        "Chọc ghẹo",
        ">mock [nội dung], >shout [nội dung], >etou [nội dung], >owo \n >penis [@người] <:cuoi_deu:772700153806716928>, >simprate [@người] <:meow_woah:759037054968397904> \n >nhagiatran (>nvat) [nội dung], >hasagi, >fine, >thankyou, >tth, >buon, >thuoc, >gud \n >bonk, >luv, >hug [@người], >kkk, >shiba, >corgi, >meme, >mademeuwu",
    ),
    (
        "Khác",
        ">createvote [message id] thêm emoji vote vào tin nhắn \n >delete [số tin, mặc định 5] (>rmmsg) xoá tin nhắn, chỉ ở channel cho phép \n >confession (>cfs): nhắn riêng cho bot, chọn server rồi gửi nội dung, cfs sẽ lên channel confession. Sửa hay xoá tin đã gửi cho bot thì cfs cũng sửa hay xoá theo",
    ),
];

/// The command names written after a `>` in `text`.
fn names_in(text: &str) -> impl Iterator<Item = &str> {
    text.split('>')
        .skip(1)
        .filter_map(|rest| rest.split(|c: char| !c.is_ascii_alphanumeric()).next())
        .filter(|name| !name.is_empty())
}

/// The overview lines that mention `command`, by its name or any alias.
pub fn usage(command: &Command, prefix: &str) -> String {
    let is_named = |name: &str| {
        std::iter::once(&command.name)
            .chain(&command.aliases)
            .any(|own| own.eq_ignore_ascii_case(name))
    };
    let lines: Vec<&str> = OVERVIEW
        .iter()
        .flat_map(|(_, text)| text.lines())
        .filter(|line| names_in(line).any(is_named))
        .map(str::trim)
        .collect();
    with_prefix(&lines.join("\n"), prefix)
}

/// Shiba's help embed. Every `>` command name is shown with the configured `prefix`.
pub fn help_embed(prefix: &str) -> CreateEmbed {
    let p = |text: &str| with_prefix(text, prefix);
    CreateEmbed::new()
        .colour(Colour::RED)
        .author(CreateEmbedAuthor::new("Thông tin nhanh:"))
        .description(p("Gõ \" >help {tên lệnh} \" (vd \" >help autoleave \") hoặc /help để xem chi tiết từng lệnh."))
        .fields(OVERVIEW.iter().map(|(name, text)| (*name, p(text), false)))
}

/// Shiba's own help. `>help <command>` answers like `/help <command>`; with nothing
/// typed it shows the overview.
#[poise::command(prefix_command)]
pub async fn help(ctx: Context<'_>, #[rest] command: Option<String>) -> Result<(), CommandError> {
    let embed = match command {
        Some(name) => crate::commands::help::command_embed(ctx, &name)?,
        None => help_embed(&ctx.data().config.shiba.prefix),
    };
    ctx.send(
        CreateReply::default()
            .embed(embed)
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;
    Ok(())
}

/// Seal messages away, only in the channels Shiba allows it in.
#[poise::command(prefix_command, aliases("rmmsg", "delete"))]
pub async fn remove_msg(
    ctx: Context<'_>,
    #[rest] typed: Option<String>,
) -> Result<(), CommandError> {
    if !ctx
        .data()
        .config
        .shiba
        .purge_channels
        .contains(&ctx.channel_id())
    {
        return say(ctx, "Êi, đừng lạm dụng phong ấn, sẽ bị tha hoá bởi quyền lực đó bạn ơi <:pepe_deepthink:758735705912115203>").await;
    }

    delete_invocation(ctx).await;

    let nick = {
        let guild = ctx.guild();
        guild
            .as_ref()
            .and_then(|guild| guild.members.get(&ctx.author().id))
            .map(|member| {
                member
                    .nick
                    .clone()
                    .unwrap_or_else(|| member.user.name.clone())
            })
            .unwrap_or_else(|| ctx.author().name.clone())
    };

    let sealed = match purge_count(typed.as_deref()) {
        // The invocation is sealed too, so one more message goes than was counted.
        Some(count) => {
            seal(ctx, count).await;
            format!("{}", u32::from(count) + 1)
        }
        // A typo must not wipe the channel: say so and delete nothing.
        None => {
            return say(
                ctx,
                &format!("Nhập số tin nhắn từ 1 tới {PURGE_MAX} thôi má."),
            )
            .await;
        }
    };

    say(
        ctx,
        &format!("**{nick}** *đã phong ấn {sealed} tin nhắn vào hư vô* ***mãi mãi.***"),
    )
    .await
}

/// Delete the newest `count` messages of the channel, one by one.
async fn seal(ctx: Context<'_>, count: u8) {
    let messages = ctx
        .channel_id()
        .messages(ctx.http(), GetMessages::new().limit(count))
        .await
        .unwrap_or_default();

    for message in messages {
        if let Err(error) = message.delete(ctx.http()).await {
            warn!(error = ?error, "a message stayed where it was");
        }
    }
}

/// React to a message with every emoji its text is made of.
#[poise::command(prefix_command)]
pub async fn createvote(
    ctx: Context<'_>,
    #[rest] typed: Option<String>,
) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    let message = match typed
        .as_deref()
        .map(str::trim)
        .filter(|typed| !typed.is_empty())
    {
        Some(id) => {
            let id = id.parse::<u64>().ok().filter(|id| *id != 0);
            match id {
                Some(id) => ctx
                    .channel_id()
                    .message(ctx.http(), MessageId::new(id))
                    .await
                    .ok(),
                None => None,
            }
        }
        // The invocation is already gone, so this is the most recent message left.
        None => ctx
            .channel_id()
            .messages(ctx.http(), GetMessages::new().limit(1))
            .await
            .ok()
            .and_then(|messages| messages.into_iter().next()),
    };

    let Some(message) = message else {
        return say(ctx, "Không tìm thấy tin nhắn nào để thêm emoji, thử lại coi <:pepe_suicide:758735705882361887>").await;
    };

    for emoji in vote_emojis(&message.content) {
        if let Err(error) = message.react(ctx.http(), emoji).await {
            warn!(error = ?error, "a vote reaction was refused");
        }
    }

    Ok(())
}

/// Post who ran which command, where, to the log channel.
pub async fn log_invocation(ctx: Context<'_>) {
    let Some(channel) = ctx.data().config.shiba.log_channel else {
        return;
    };
    if !should_log(ctx.invoked_command_name()) {
        return;
    }

    let message = log_text(ctx);
    if let Err(error) = channel
        .send_message(
            ctx.http(),
            CreateMessage::new()
                .content(message)
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await
    {
        warn!(error = ?error, "the command log was not posted");
    }
}

/// The line the log channel gets, in the shape the old bot wrote.
fn log_text(ctx: Context<'_>) -> String {
    let author = format!("<@{}>", ctx.author().id.get());
    let guild = ctx.guild();
    let channel = guild
        .as_ref()
        .and_then(|guild| guild.channels.get(&ctx.channel_id()))
        .map(|channel| format!("#{}", channel.name))
        .unwrap_or_else(|| format!("<#{}>", ctx.channel_id().get()));
    let server = guild
        .as_ref()
        .map(|guild| guild.name.clone())
        .unwrap_or_else(|| "direct message".to_owned());

    format!(
        "{author} run `{}` in channel `{channel}` in server `{server}`",
        text::clip(&ctx.invocation_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn purge_count_defaults_to_five_and_stays_within_a_hundred() {
        assert_eq!(purge_count(None), Some(5));
        assert_eq!(purge_count(Some("")), Some(5));
        assert_eq!(purge_count(Some("5")), Some(5));
        assert_eq!(purge_count(Some("0")), None);
        assert_eq!(purge_count(Some("101")), None);
        assert_eq!(purge_count(Some("abc")), None);
        assert_eq!(purge_count(Some("100")), Some(100));
    }

    #[test]
    fn vote_emojis_reads_every_line_in_order() {
        let emojis = vote_emojis(
            "<:amongus_VOTED:764909622754017322>\n\
             <a:party_parrot:123456789012345678>\n\
             🎲 and 🐶\n\
             <:meow_huh:759037054725128242>",
        );

        assert_eq!(emojis.len(), 5);
        assert_eq!(
            emojis[0],
            ReactionType::Custom {
                animated: false,
                id: EmojiId::new(764909622754017322),
                name: Some("amongus_VOTED".to_owned()),
            }
        );
        assert_eq!(
            emojis[1],
            ReactionType::Custom {
                animated: true,
                id: EmojiId::new(123456789012345678),
                name: Some("party_parrot".to_owned()),
            }
        );
        assert_eq!(emojis[2], ReactionType::Unicode("🎲".to_owned()));
        assert_eq!(emojis[3], ReactionType::Unicode("🐶".to_owned()));
        assert_eq!(
            emojis[4],
            ReactionType::Custom {
                animated: false,
                id: EmojiId::new(759037054725128242),
                name: Some("meow_huh".to_owned()),
            }
        );
    }

    #[test]
    fn the_log_leaves_confessions_out() {
        assert!(!should_log("confession"));
        assert!(!should_log("cfs"));
        assert!(should_log("roll"));
        assert!(should_log("remove_msg"));
    }

    #[test]
    fn the_help_embed_fits_discord_and_points_at_slash_help() {
        let body = serde_json::to_value(help_embed("!")).expect("the help embed is JSON");
        let fields = body["fields"].as_array().expect("the help has fields");

        assert!(fields.len() <= 25, "{} fields", fields.len());
        for field in fields {
            assert!(field["name"].as_str().unwrap().chars().count() <= 256);
            assert!(field["value"].as_str().unwrap().chars().count() <= 1024);
        }

        let description = body["description"].as_str().unwrap();
        assert!(description.contains("/help") && description.contains("!help"));
        let total = description.chars().count()
            + fields
                .iter()
                .map(|f| {
                    f["name"].as_str().unwrap().chars().count()
                        + f["value"].as_str().unwrap().chars().count()
                })
                .sum::<usize>();
        assert!(total <= 6000, "{total} characters, Discord takes 6000");
        let text = body.to_string();
        assert!(!text.contains(">roll"), "a hardcoded `>` is left");
        assert!(
            text.contains("<:cuoi_deu:772700153806716928>"),
            "an emoji lost its `>`"
        );
    }

    /// The overview names every prefix command, by its name or one of its aliases, so it
    /// cannot fall behind the bot again.
    #[test]
    fn the_help_embed_names_every_prefix_command() {
        let text = serde_json::to_value(help_embed(">"))
            .unwrap()
            .to_string()
            .to_lowercase();
        let named: std::collections::HashSet<&str> = text
            .split('>')
            .skip(1)
            .map(|rest| {
                rest.split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap()
            })
            .collect();

        let commands = crate::bot::all_commands(&Default::default(), &Default::default());
        let missing: Vec<_> = commands
            .iter()
            .filter(|c| c.prefix_action.is_some() || !c.subcommands.is_empty())
            .filter(|c| c.slash_action.is_none() || c.prefix_action.is_some())
            .filter(|c| {
                !std::iter::once(&c.name)
                    .chain(&c.aliases)
                    .any(|n| named.contains(n.to_lowercase().as_str()))
            })
            .map(|c| c.name.clone())
            .collect();
        assert!(
            missing.is_empty(),
            "not in the `>help` overview: {missing:?}"
        );
    }

    /// Every command the overview advertises exists, and `>help <name>` finds something to
    /// say about it. `>next` used to be listed with its module left out of the build, and
    /// `>help radio` answered that there is no such command.
    #[test]
    fn every_name_in_the_overview_can_be_run_and_looked_up() {
        let commands = crate::bot::all_commands(&Default::default(), &Default::default());
        for name in OVERVIEW.iter().flat_map(|(_, text)| names_in(text)) {
            let (command, _, _) = poise::find_command(&commands, name, true, &mut Vec::new())
                .unwrap_or_else(|| panic!("`>{name}` is listed but does not exist"));
            assert!(command.prefix_action.is_some(), "`>{name}` is slash-only");
            assert!(
                crate::commands::help::find(&commands, name).is_some(),
                "`>help {name}` finds nothing"
            );
            assert!(!usage(command, "!").is_empty(), "`>help {name}` is empty");
        }

        let pl = poise::find_command(&commands, "pl", true, &mut Vec::new())
            .unwrap()
            .0;
        let text = usage(pl, "!");
        assert!(
            text.contains("!pl save") && text.contains("!pl delete"),
            "{text}"
        );
        assert!(!text.contains("!guess") && !text.contains(">pl"), "{text}");
        assert!(crate::commands::help::find(&commands, "khongco").is_none());
        assert!(crate::commands::help::find(&commands, " ").is_none());
        assert!(crate::commands::help::find(&commands, "pl save").is_some());
    }
}
