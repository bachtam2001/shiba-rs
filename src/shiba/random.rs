//! Shiba's random commands, ported from `rand.py` of the Python Shiba.
//!
//! The replies and the custom emoji are copied verbatim. The limits, the parsing and
//! the picks are pure functions, so they can be tested without a Discord connection.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use crate::models::{alias::Context, error::CommandError};
use chrono::{DateTime, FixedOffset, TimeDelta, Utc};
use poise::CreateReply;
use rand::RngExt;
use rand::seq::IndexedRandom;
use serenity::all::{
    ChannelId, Colour, CreateAllowedMentions, CreateEmbed, CreateEmbedFooter, EditMessage, EmojiId,
    Message, ReactionType, User, UserId,
};
use std::ops::RangeInclusive;
use std::time::Duration;
use tokio::time::sleep;
use tracing::warn;

use super::say;

/// How long a countdown may run at the shortest.
pub const ROLL_MIN: u64 = 5;

/// How long a countdown may run at the most.
pub const ROLL_MAX: u64 = 90;

/// How many seconds `>rollroom` counts down when nothing is typed.
const ROLLROOM_DEFAULT: u64 = 1;

/// The timezone the countdowns are shown in, UTC+7.
const SHIBA_OFFSET: i32 = 7 * 3600;

/// The custom emoji `>roll` asks people to react with.
const VOTED_EMOJI_ID: u64 = 764909622754017322;

/// The custom emoji name of [`VOTED_EMOJI_ID`].
const VOTED_EMOJI_NAME: &str = "amongus_VOTED";

/// What Shiba replies when the argument is not a number.
const INVALID: &str =
    "Nhập không hợp lệ rồi bạn ơi, thất bại quá đi <:pepe_suicide:758735705882361887>";

/// The footer Shiba sets when nobody may be picked.
const NO_WINNER: &str = "Không tìm thấy người may mắn tiếp theo. 404 Not Found!!!";

/// A number of seconds: the typed one, `default` when nothing is typed, raised to `min`
/// and lowered to [`ROLL_MAX`]. `None` when the argument is not a number at all.
pub fn parse_seconds(input: Option<&str>, default: u64, min: u64) -> Option<u64> {
    let typed = input.map(str::trim).filter(|typed| !typed.is_empty());
    let seconds = match typed {
        Some(typed) => typed.parse::<u64>().ok()?,
        None => default,
    };

    Some(seconds.max(min).min(ROLL_MAX))
}

/// The choices of a `>choose` argument, split on commas. `a,b, c` is the same list as
/// `a, b, c`, and empty ones are dropped.
pub fn parse_choices(input: &str) -> Vec<&str> {
    input
        .split(',')
        .map(str::trim)
        .filter(|choice| !choice.is_empty())
        .collect()
}

/// The turn range of `>remainTurn`, `None` when it does not lie between 1 and 20.
pub fn turn_range(min: i64, max: i64) -> Option<RangeInclusive<i64>> {
    if min < 1 || max > 20 || min > max {
        return None;
    }
    Some(min..=max)
}

/// The clock time a roll ends at, in UTC+7.
pub fn end_time(seconds: u64) -> String {
    end_time_at(Utc::now(), seconds)
}

/// The same, from a given moment, so the timezone can be tested.
fn end_time_at(now: DateTime<Utc>, seconds: u64) -> String {
    let shift = TimeDelta::seconds(i64::try_from(seconds).unwrap_or(i64::MAX));
    (now + shift)
        .with_timezone(&shiba_timezone())
        .format("%H:%M:%S")
        .to_string()
}

fn shiba_timezone() -> FixedOffset {
    FixedOffset::east_opt(SHIBA_OFFSET).expect("seven hours is a valid offset")
}

/// Tease the next person by reaction.
#[poise::command(prefix_command)]
pub async fn roll(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let Some(seconds) = parse_seconds(typed.as_deref(), ROLL_MIN, ROLL_MIN) else {
        return say(ctx, INVALID).await;
    };
    let end = end_time(seconds);

    let reply = ctx
        .send(
            CreateReply::default()
                .embed(roll_embed(ctx, &end, seconds))
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await?;
    let mut vote_message = reply.into_message().await?;

    let voted = react_to_vote(ctx, &vote_message).await;
    count_down(ctx, &mut vote_message, seconds, &end, true).await?;

    match voted_reactor(ctx, &vote_message, &voted).await? {
        Some(chosen) => {
            let name = chosen.name;
            finish(
                ctx,
                &mut vote_message,
                &end,
                &format!("Người lên thớt tiếp theo chính là {name}"),
            )
            .await?;
            announce(ctx, chosen.id, "<:meow_woah:759037054968397904>").await
        }
        None => {
            finish(ctx, &mut vote_message, &end, NO_WINNER).await?;
            say(
                ctx,
                "Không vote sao tôi random đây hả mấy ba? <:voli:784077759001526272>",
            )
            .await
        }
    }
}

/// Tease the next person in the caller's voice channel.
#[poise::command(prefix_command)]
pub async fn rollroom(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let Some(seconds) = parse_seconds(typed.as_deref(), ROLLROOM_DEFAULT, ROLLROOM_DEFAULT) else {
        return say(ctx, INVALID).await;
    };
    let Some(channel) = voice_channel(ctx) else {
        return say(ctx, "Bạn chưa kết nối đến channel!").await;
    };
    let end = end_time(seconds);

    let reply = ctx
        .send(
            CreateReply::default()
                .embed(roll_embed(ctx, &end, seconds))
                .allowed_mentions(CreateAllowedMentions::new()),
        )
        .await?;
    let mut vote_message = reply.into_message().await?;
    count_down(ctx, &mut vote_message, seconds, &end, false).await?;

    // The channel is read again now, so nobody who left is teased, and the caller never
    // is.
    let people = listeners(ctx, channel);
    let candidates: Vec<&(UserId, String)> = people
        .iter()
        .filter(|(user_id, _)| *user_id != ctx.author().id)
        .collect();

    let chosen = if people.len() >= 2 {
        let mut rng = rand::rng();
        candidates.choose(&mut rng).copied()
    } else {
        None
    };

    let footer = match chosen {
        Some((_, name)) => format!("Người lên thớt tiếp theo chính là {name}"),
        None => NO_WINNER.to_owned(),
    };
    finish(ctx, &mut vote_message, &end, &footer).await?;

    match chosen {
        Some((user_id, _)) => announce(ctx, *user_id, "<:pikachu_smile:767261524879867914>").await,
        None => {
            say(
                ctx,
                "Ủa đâu mất tiêu hết rồi mấy ba? <:meo_chmuahme:772813299251150849>",
            )
            .await
        }
    }
}

/// List who is in the caller's voice channel.
#[poise::command(prefix_command)]
pub async fn listroom(ctx: Context<'_>) -> Result<(), CommandError> {
    let Some(channel) = voice_channel(ctx) else {
        return say(
            ctx,
            "Không join room kêu list room ra kiểu gì ba? <:voli:784077759001526272>",
        )
        .await;
    };

    let name = {
        let guild = ctx.guild();
        guild
            .as_ref()
            .and_then(|guild| guild.channels.get(&channel))
            .map(|channel| channel.name.clone())
            .unwrap_or_else(|| format!("<#{}>", channel.get()))
    };

    let people = listeners(ctx, channel);
    let names: Vec<&str> = people.iter().map(|(_, name)| name.as_str()).collect();

    let embed = CreateEmbed::new()
        .title("Danh sách những người đang chơi ToD đâyy <:meow_woah:759037054968397904>")
        .colour(ctx.author().accent_colour.unwrap_or(Colour::RED))
        .field(
            format!("Những người trong #{name} gồm có: "),
            names.join(", "),
            false,
        )
        .footer(CreateEmbedFooter::new(
            "Người may mắn tiếp theo sẽ là ai đây???",
        ));

    ctx.send(
        CreateReply::default()
            .embed(embed)
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;
    Ok(())
}

/// Pick one of the choices typed after the command.
#[poise::command(prefix_command)]
pub async fn choose(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let typed = typed.unwrap_or_default();
    if typed.is_empty() {
        return say(
            ctx,
            "Nhập vào đàng hoàng coi <:meow_glance:758735706360774666>",
        )
        .await;
    }

    let choices = parse_choices(&typed);
    match choices.len() {
        0 => {
            say(
                ctx,
                "Nhập vào đàng hoàng coi <:meow_glance:758735706360774666>",
            )
            .await
        }
        // One choice that is more than one character long is a whole sentence cut by
        // a comma nobody typed.
        1 if typed.chars().count() > 1 => {
            say(ctx, "Tính exploit gì đây <:meow_glance:758735706360774666>").await
        }
        1 => {
            say(
                ctx,
                &format!(
                    "Có đáp án rõ ràng thế lại còn gì hả <@{}> <:meow_glance:758735706360774666>",
                    ctx.author().id.get()
                ),
            )
            .await
        }
        _ => {
            let chosen = {
                let mut rng = rand::rng();
                choices.choose(&mut rng).copied()
            };
            let chosen = chosen.unwrap_or_default();
            say(
                ctx,
                &format!(
                    "Tôi chọn `{chosen}` nhé <@{}> <:meow_huh:759037054725128242>",
                    ctx.author().id.get()
                ),
            )
            .await
        }
    }
}

/// Say how many more turns of the game are left.
///
/// The command keeps Shiba's camelCase name, so `>remainTurn` is typed as it always was.
#[poise::command(prefix_command, rename = "remainTurn")]
pub async fn remain_turn(
    ctx: Context<'_>,
    min: Option<String>,
    max: Option<String>,
) -> Result<(), CommandError> {
    let bounds = turn_range(bound(min, 1), bound(max, 10));
    let Some(range) = bounds else {
        return say(
            ctx,
            "Nhập vào không đúng (chỉ từ 1 đến 20) hoặc nhập dữ liệu sai <:frog_noo:759037055036031007>",
        )
        .await;
    };

    let turn = {
        let mut rng = rand::rng();
        rng.random_range(range)
    };
    say(ctx, &format!("Hãy chơi thêm {turn} lượt nữa!")).await
}

/// One bound of `>remainTurn`: the typed number, or `default`.
fn bound(typed: Option<String>, default: i64) -> i64 {
    typed
        .as_deref()
        .map(str::trim)
        .filter(|typed| !typed.is_empty())
        .and_then(|typed| typed.parse::<i64>().ok())
        .unwrap_or(default)
}

/// The roll embed, with `left` seconds still to run.
fn roll_embed(ctx: Context<'_>, end: &str, left: u64) -> CreateEmbed {
    let footer = format!("Kết thúc trong {left} giây nữa!");
    roll_footer(ctx, end, &footer)
}

/// The roll embed with a footer of its own, once the roll is over.
fn roll_footer(ctx: Context<'_>, end: &str, footer: &str) -> CreateEmbed {
    CreateEmbed::new()
        .title("Ai là người tiếp theo?!")
        .colour(ctx.author().accent_colour.unwrap_or(Colour::RED))
        .field("Kết thúc vào: ", end, false)
        .footer(CreateEmbedFooter::new(footer.to_owned()))
}

/// Wait out a roll, editing the countdown in the footer: five seconds at a time while
/// more than [`ROLL_MIN`] are left, one second at a time after that. `long` is off for
/// `>rollroom`, which only ever counts one second at a time.
async fn count_down(
    ctx: Context<'_>,
    message: &mut Message,
    seconds: u64,
    end: &str,
    long: bool,
) -> Result<(), CommandError> {
    let mut left = seconds;
    while left > 0 {
        let step = if long && left > ROLL_MIN { 5 } else { 1 };
        sleep(Duration::from_secs(step)).await;
        left = left.saturating_sub(step);
        message
            .edit(
                ctx.http(),
                EditMessage::new().embed(roll_embed(ctx, end, left)),
            )
            .await?;
    }
    Ok(())
}

/// React with the vote emoji, falling back to a die when the custom one is refused.
async fn react_to_vote(ctx: Context<'_>, message: &Message) -> ReactionType {
    let custom = ReactionType::Custom {
        animated: false,
        id: EmojiId::new(VOTED_EMOJI_ID),
        name: Some(VOTED_EMOJI_NAME.to_owned()),
    };
    let die = ReactionType::Unicode("🎲".to_owned());

    for emoji in [custom, die.clone()] {
        match message.react(ctx.http(), emoji.clone()).await {
            Ok(_) => return emoji,
            Err(error) => warn!(error = ?error, "a reaction was refused"),
        }
    }
    die
}

/// The person who reacted with the vote emoji, bots left out.
async fn voted_reactor(
    ctx: Context<'_>,
    message: &Message,
    voted: &ReactionType,
) -> Result<Option<User>, CommandError> {
    let bot_id = ctx.cache().current_user().id;
    let after: Option<UserId> = None;

    let voters = ctx
        .channel_id()
        .reaction_users(ctx.http(), message.id, voted.clone(), Some(100), after)
        .await?
        .into_iter()
        .filter(|user| !user.bot && user.id != bot_id)
        .collect::<Vec<_>>();

    let mut rng = rand::rng();
    Ok(voters.choose(&mut rng).cloned())
}

/// Set the winner in the footer of the roll message.
async fn finish(
    ctx: Context<'_>,
    message: &mut Message,
    end: &str,
    footer: &str,
) -> Result<(), CommandError> {
    message
        .edit(
            ctx.http(),
            EditMessage::new().embed(roll_footer(ctx, end, footer)),
        )
        .await?;
    Ok(())
}

/// Announce the winner: the one reply in which a mention may really ping.
async fn announce(ctx: Context<'_>, winner: UserId, emoji: &str) -> Result<(), CommandError> {
    ctx.send(
        CreateReply::default()
            .content(format!("Ỏ, tới bạn kìa <@{}> {emoji}", winner.get()))
            .allowed_mentions(CreateAllowedMentions::new().users([winner])),
    )
    .await?;
    Ok(())
}

/// The voice channel the caller is in, read from the cache.
fn voice_channel(ctx: Context<'_>) -> Option<ChannelId> {
    ctx.guild()?
        .voice_states
        .get(&ctx.author().id)
        .and_then(|state| state.channel_id)
}

/// The people in a voice channel, read from the cache at the moment they are needed,
/// as `(id, name)` so the caller never keeps a cached reference across an await.
fn listeners(ctx: Context<'_>, channel: ChannelId) -> Vec<(UserId, String)> {
    let bot_id = ctx.cache().current_user().id;
    let guild = ctx.guild();
    let Some(guild) = guild.as_ref() else {
        return Vec::new();
    };

    let mut people = Vec::new();
    for (user_id, state) in &guild.voice_states {
        if state.channel_id != Some(channel) || *user_id == bot_id {
            continue;
        }
        let Some(user) = ctx.cache().user(*user_id) else {
            continue;
        };
        if user.bot {
            continue;
        }
        people.push((*user_id, user.name.clone()));
    }
    people
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    #[test]
    fn seconds_are_clamped_between_the_minimum_and_ninety() {
        assert_eq!(parse_seconds(None, ROLL_MIN, ROLL_MIN), Some(5));
        assert_eq!(parse_seconds(Some(""), ROLL_MIN, ROLL_MIN), Some(5));
        assert_eq!(
            parse_seconds(Some("0"), ROLL_MIN, ROLL_MIN),
            Some(5),
            "nothing raises the default"
        );
        assert_eq!(
            parse_seconds(Some("1"), ROLL_MIN, ROLL_MIN),
            Some(5),
            "below the minimum"
        );
        assert_eq!(
            parse_seconds(Some("500"), ROLL_MIN, ROLL_MIN),
            Some(90),
            "above the maximum"
        );
        assert_eq!(parse_seconds(Some("30"), ROLL_MIN, ROLL_MIN), Some(30));
        assert_eq!(parse_seconds(Some("abc"), ROLL_MIN, ROLL_MIN), None);
        assert_eq!(
            parse_seconds(Some("-3"), ROLL_MIN, ROLL_MIN),
            None,
            "not a number"
        );
        assert_eq!(
            parse_seconds(None, ROLLROOM_DEFAULT, ROLLROOM_DEFAULT),
            Some(1),
            ">rollroom starts at one second"
        );
    }

    #[test]
    fn choices_split_on_commas_and_drop_empty_ones() {
        assert_eq!(parse_choices("a,b, c"), ["a", "b", "c"]);
        assert_eq!(parse_choices("a, ,b"), ["a", "b"]);
        assert_eq!(parse_choices("a"), ["a"]);
        assert_eq!(parse_choices(",,,"), Vec::<&str>::new());
    }

    #[test]
    fn turn_range_needs_one_to_twenty() {
        assert_eq!(turn_range(5, 2), None);
        assert_eq!(turn_range(1, 21), None);
        assert_eq!(turn_range(0, 5), None);
        assert_eq!(turn_range(3, 3), Some(3..=3));
        assert_eq!(turn_range(1, 20), Some(1..=20));
    }

    #[test]
    fn the_end_time_is_seven_hours_ahead_of_utc() {
        let start = Utc.with_ymd_and_hms(2026, 12, 19, 2, 0, 0).unwrap();
        assert_eq!(end_time_at(start, 0), "09:00:00");
        assert_eq!(end_time_at(start, 3600), "10:00:00");
    }
}
