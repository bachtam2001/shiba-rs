//! Shiba's text commands, ported from `funny.py` in the Python Shiba.
//!
//! The replies, aliases and custom emoji are copied verbatim. The transforms of user
//! text live in [`super::text`] so they can be tested without Discord.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use crate::models::{alias::Context, error::CommandError};
use rand::RngExt;
use rand::seq::IndexedRandom;
use serde_json::Value;
use serenity::all::UserId;
use tracing::warn;

use super::{delete_invocation, resolve_name, say, say_image, text};

/// The user whose `>penis` is always the longest.
const LONGEST: UserId = UserId::new(443116194275524619);

/// The user whose `>simprate` is always above 90.
const REAL_SIMP: UserId = UserId::new(340643391618547712);

/// The GIF `>shout` posts.
const SHOUT_GIF: &str =
    "https://media1.tenor.com/images/9b29ee560a03a7441490e95778922aaa/tenor.gif";

/// The GIF `>shiba` posts.
const SHIBA_GIF: &str = "https://i.redd.it/y0o3u4ddkfs71.gif";

/// The GIF `>corgi` posts.
const CORGI_GIF: &str = "https://c.tenor.com/QfBQk0quoS8AAAAM/corgi-cute.gif";

/// The GIF `>gud` posts.
const GUD_GIF: &str = "https://i.redd.it/isvpnmalxks71.gif";

/// The Yasuo GIF used whenever Tenor has nothing to show.
const YASUO_GIF: &str = "https://c.tenor.com/WGSFhjmEBm4AAAAC/yasuo-lol.gif";

/// Yasuo's lines, one is picked at random by `>hasagiii`.
const YASUO_QUOTES: &[&str] = &[
    "Death is like the wind - always by my side.",
    "No cure for fools.",
    "Whispers in the wind speak of a masked swordsman with two blades.",
    "A sword's poor company for a long road.",
    "My honor left a long time ago.",
    "No-one is promised tomorrow.",
    "Follow the wind, but watch your back.",
    "This blade never gets any lighter.",
    "Virtue is no more than a luxury.",
    "The road to ruin is shorter than you think.",
    "Sleep is for the guiltless.",
    "Justice. That's a pretty word.",
    "Hmph. One step ahead of the past.",
    "A wanderer isn't always lost.",
    "Just looking for a road home.",
    "Never could stay in one place.",
    "I will follow this path until the end.",
    "Honor is in the heart, not the name.",
    "I will not forget who I am.",
    "This story is not yet finished.",
    "Is a leaf's only purpose to fall?",
    "Hmh... dying's the easy part.",
];

/// How many Yasuo GIFs Tenor returns in one search, and so how many can be picked.
const TENOR_LIMIT: usize = 50;

/// The `>at` line, with the mood filled into all three sentences.
const AT_TITLE: &str = "Nhà giả trân học Nguyễn Võ Anh Thư đã từng nói rằng:";

/// What `>finee` says about everyone's tears.
const TEARS: &str = "đã cố tỏ ra là mình ổn, nhưng sâu bên trong nước mắt là protein (lysozyme, lactoferrin và lipocalin), enzyme, chất béo, chất chuyển hóa (metabolites) và chất điện phân (electrolytes)";

/// Mock whatever is typed, or the caller's own name when nothing is.
#[poise::command(prefix_command)]
pub async fn mock(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    let source = typed
        .filter(|typed| !typed.is_empty())
        .unwrap_or_else(|| author(ctx).to_owned());
    let mocked = {
        let mut rng = rand::rng();
        text::mock(&source, &mut rng)
    };

    say(ctx, &mocked).await
}

/// Shout at whatever is typed, then sign it and post the GIF.
#[poise::command(prefix_command)]
pub async fn shout(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    say(ctx, &text::shout(&typed.unwrap_or_default())).await?;
    say(ctx, &sign_off(ctx)).await?;
    say_image(ctx, SHOUT_GIF).await
}

#[poise::command(prefix_command, aliases("uwu", "UwU", "owo", "OwO"))]
pub async fn uwuwu(ctx: Context<'_>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    say(ctx, "**uwu**").await?;
    say(ctx, &sign_off(ctx)).await
}

#[poise::command(prefix_command)]
pub async fn etou(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    match typed.filter(|typed| !typed.is_empty()) {
        Some(typed) => say(ctx, &format!("{typed}... 👉👈")).await?,
        None => say(ctx, "etou... 👉👈").await?,
    }
    say(ctx, &sign_off(ctx)).await
}

/// How long the `>penis` is: random, or the longest for [`LONGEST`].
#[poise::command(prefix_command)]
pub async fn penis(ctx: Context<'_>, #[rest] name: Option<String>) -> Result<(), CommandError> {
    let typed = name.unwrap_or_default();
    let mut length = rand::rng().random_range(0..=15);
    if typed.is_empty() && ctx.author().id == LONGEST {
        length = 15;
    }

    let mut penis = String::from("8D");
    for _ in 0..length {
        penis.insert(1, '=');
    }

    if typed.is_empty() {
        say(
            ctx,
            &format!(
                "get rekt kid, your dick is just this {penis} long <:meow_lovelybutt:759037054507810838>"
            ),
        )
        .await
    } else if penis.chars().count() > 12 {
        let name = capitalize_first(&typed);
        say(
            ctx,
            &format!("WOW! {name} is this {penis} long! <:pepe_jesuschrist:758735706267844650>"),
        )
        .await
    } else {
        let name = capitalize_first(&typed);
        say(ctx, &format!("{name} dick is this {penis} long")).await
    }
}

/// The simp rate of whoever asked, or of whoever is named.
#[poise::command(prefix_command)]
pub async fn simprate(ctx: Context<'_>, #[rest] name: Option<String>) -> Result<(), CommandError> {
    let typed = name.unwrap_or_default();
    // Naming the simp by hand counts as proof.
    let proof =
        ctx.author().id == REAL_SIMP || ctx.invocation_string().contains(&REAL_SIMP.to_string());
    let rate = {
        let mut rng = rand::rng();
        if proof {
            rng.random_range(90..=100)
        } else {
            rng.random_range(0..=100)
        }
    };

    let (name, to_be) = if typed.is_empty() {
        ("you", "are")
    } else {
        (typed.as_str(), "is")
    };

    if rate < 15 {
        say(
            ctx,
            &format!(
                "Ah I see, just {rate}%. {name} {to_be} the man of culture as well. <:hutthuoc:779543902617206804>"
            ),
        )
        .await
    } else if rate > 80 {
        let name = capitalize_first(&typed);
        say(
            ctx,
            &format!(
                "WOW! {rate}%! {name} {to_be} such a simp! <:pepe_jesuschrist:758735706267844650>"
            ),
        )
        .await
    } else {
        let name = capitalize_first(&typed);
        say(ctx, &format!("{name} {to_be} {rate}% simp")).await
    }
}

/// The Nguyễn Võ Anh Thư quote, with the mood filled in.
#[poise::command(prefix_command, aliases("nhagiatran", "nvat"))]
pub async fn at(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let typed = typed.unwrap_or_else(|| "trầm cảm".to_owned());

    say(
        ctx,
        &format!(
            "{AT_TITLE}\n'*Đừng {typed}!\nTại sao bạn lại {typed} khi bạn có thể không {typed} nữa?* '"
        ),
    )
    .await
}

#[poise::command(prefix_command)]
pub async fn shiba(ctx: Context<'_>) -> Result<(), CommandError> {
    say_image(ctx, SHIBA_GIF).await
}

#[poise::command(prefix_command)]
pub async fn corgi(ctx: Context<'_>) -> Result<(), CommandError> {
    say_image(ctx, CORGI_GIF).await
}

#[poise::command(prefix_command, aliases("gudbot", "gudboy"))]
pub async fn gud(ctx: Context<'_>) -> Result<(), CommandError> {
    say(
        ctx,
        &format!(
            "Cảm ơn nheee {} <:meow_lovelybutt:759037054507810838>",
            author(ctx)
        ),
    )
    .await?;
    say_image(ctx, GUD_GIF).await
}

/// A Yasuo line, with a Tenor GIF when the API has one.
#[poise::command(prefix_command, aliases("hasagi", "yasou"))]
pub async fn hasagiii(ctx: Context<'_>) -> Result<(), CommandError> {
    let quote = {
        let mut rng = rand::rng();
        YASUO_QUOTES
            .choose(&mut rng)
            .expect("there are always quotes")
            .to_owned()
    };
    let pick = {
        let mut rng = rand::rng();
        rng.random_range(0..TENOR_LIMIT)
    };

    let gif = match tenor_yasuo_gif(pick).await {
        Tenor::Gif(url) => url,
        // Tenor answered that there is nothing to show: say so, then use the fixed GIF.
        Tenor::Empty => {
            say(
                ctx,
                &format!("{} I didn't found any yasuo gifs", author(ctx)),
            )
            .await?;
            YASUO_GIF.to_owned()
        }
        Tenor::Unavailable => YASUO_GIF.to_owned(),
    };

    say(ctx, &format!("**{quote}** - *_Yasou_*")).await?;
    say(ctx, &gif).await
}

#[poise::command(prefix_command, aliases("fine", "imfine"))]
pub async fn finee(ctx: Context<'_>, #[rest] name: Option<String>) -> Result<(), CommandError> {
    let target = resolve_name(ctx, &name.unwrap_or_default());

    say(ctx, &format!("**{target}** {TEARS}")).await
}

/// The farewell to someone leaving the team.
#[poise::command(prefix_command, aliases("thankyou", "thankyouAT"))]
pub async fn tyat(ctx: Context<'_>, #[rest] name: Option<String>) -> Result<(), CommandError> {
    let target = resolve_name(ctx, &name.unwrap_or_default());
    let hashtag = text::hashtag(&target);

    say(
        ctx,
        &format!(
            "...Nhớ ngày nào tôi cùng **{target}** còn dẫn dắt từng bước chân chập chững trên con đường chơi LOL. Nôm vậy mà cũng đã được gần một năm. Sao mà quên đường những lúc cùng **{target}** và những người anh em FWB khác chinh phục biết bao trận chiến, chu du qua bao nhiệm vụ. Thậm chí có lúc tưởng chừng như gục ngã, song, mọi người đã cùng nhau mỉm cười và vượt qua.\n\n\tGiờ đây, **{target}** đã cũng tìm được những bến đỗ mới, nơi thực sự đem lại những khoảnh khắc tỏa sáng và hạnh phúc cho mình. Dẫu khó khăn để chấp nhận ngày 1 ngày 2 nhưng hơn ai hết, tôi biết rằng ai cũng nên cho những sự lựa chọn. Và **{target}** chọn điểm đến mới cho cuộc đời mình.\n\n\tNhưng không sao, miễn là chúng ta còn nhớ nhau, còn yêu thương nhau, còn đùm bọc nhau thì không gì là không thể, **{target}** nhỉ? Mong là team FWB sẽ không lạc vào nhà kho cũ kĩ trong tận sâu góc tối ký ức của **{target}**. Và cũng không quên chúc **{target}** luôn vui vẻ và thành công trên con đường và hành trình mới. Chúng tôi, team FWB, cũng sẽ tiếp tục mà không có **{target}**. Mong cả hai sẽ phát triển ngày càng vững mạnh và phồn vinh.\n\n\tMột lần nữa, chân thành cảm ơn **{target}** vì tất cả.\n\n#ThankYou{hashtag} #TeamFWB_MãiMặn"
        ),
    )
    .await
}

#[poise::command(prefix_command, aliases("tth", "ca"))]
pub async fn trongtruonghop(
    ctx: Context<'_>,
    #[rest] typed: Option<String>,
) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    let typed = typed.unwrap_or_else(|| "discord".to_owned());

    say(
        ctx,
        &format!(
            "Trong trường hợp {typed} này bị điều tra bởi các cơ quan trực thuộc bộ công an (hoặc các tổ chức chính trị tương tự phục vụ cho nhà nước CHXHCNVN), tôi khẳng định mình không liên quan tới {typed} hoặc những cá nhân khác trong {typed} này. Tôi không rõ tại sao mình lại có mặt ở đây vào thời điểm này, có lẽ tài khoản của tôi đã được thêm bởi một bên thứ ba. Tôi cũng xin khẳng định rằng mình không hề giúp sức cho những hành động chống phá Đảng và nhà nước của các thành viên trong {typed} này. Tôi cũng không quên khẳng định quyết tâm chiến thắng đại dịch Covid-19, nhấn mạnh chủ quyền không thể tranh cãi với quần đảo Hoàng Sa và Trường Sa, cũng như tính chính nghĩa của cuộc chiến giải phóng người dân Campuchia khỏi thảm họa diệt chủng Khmer Đỏ."
        ),
    )
    .await
}

#[poise::command(prefix_command, aliases("buon", "bun"))]
pub async fn dungbuon(ctx: Context<'_>) -> Result<(), CommandError> {
    delete_invocation(ctx).await;

    say(
        ctx,
        "Chúng ta không nên buồn và không có gì phải buồn thì chúng ta vẫn không buồn, buồn thì cũng buồn một chút xíu thôi chứ không đến nỗi mà buồn hoài buồn hoài, đúng hôn. Mưa nào mà hổng tạnh",
    )
    .await
}

/// Why the two named are always busy and always angry.
#[poise::command(prefix_command, aliases("thuocanthan", "anthan"))]
pub async fn thuoc(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let typed = typed.unwrap_or_default();
    let names: Vec<&str> = typed.split(", ").collect();

    if names.len() > 2 {
        return say(ctx, "Dư tên rồi má!").await;
    }

    let first = resolve_name(ctx, names.first().copied().unwrap_or_default());
    let second = match names.get(1) {
        Some(second) => resolve_name(ctx, second),
        None => author(ctx).to_owned(),
    };

    say(
        ctx,
        &format!(
            "Tại sao lúc vui {first} bao giờ cũng đang bận ?\nLúc bên {second} bao giờ cũng đang giận ?\nNói chung {second} chỉ là thuốc an thần\nVới {first} {second} chỉ là thuốc an thần <:PepeKMS:916687813582393384>"
        ),
    )
    .await
}

/// The name Shiba signs a reply with.
fn sign_off(ctx: Context<'_>) -> String {
    format!("- _{}_", author(ctx))
}

/// The caller's name as Shiba shows it.
fn author(ctx: Context<'_>) -> &str {
    ctx.author().name.as_str()
}

/// Upper-case the first letter and keep the rest as typed.
fn capitalize_first(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// What a Tenor search for Yasuo gave back.
enum Tenor {
    /// A GIF was found, `pick` is its index in the answer.
    Gif(String),
    /// Tenor answered that there is nothing to show.
    Empty,
    /// The search could not run at all -- no key, no answer, no JSON.
    Unavailable,
}

/// Search Tenor for a Yasuo GIF, picking the `pick`-th result.
async fn tenor_yasuo_gif(pick: usize) -> Tenor {
    let Ok(key) = std::env::var("TENOR_API_KEY") else {
        return Tenor::Unavailable;
    };

    let response = crate::utils::get_http_client()
        .get("https://api.tenor.com/v1/search")
        .query(&[("q", "yasuo"), ("key", key.as_str()), ("limit", "50")])
        .send()
        .await;

    let body: Value = match response {
        Ok(response) => match response
            .json()
            .await
            .inspect_err(|error| warn!(error = ?error, "tenor search returned no json"))
        {
            Ok(body) => body,
            Err(_) => return Tenor::Unavailable,
        },
        Err(error) => {
            warn!(error = ?error, "tenor search failed");
            return Tenor::Unavailable;
        }
    };

    // `"0"` is Tenor's answer for "nothing left to show".
    if body.get("next").and_then(Value::as_str) == Some("0") {
        return Tenor::Empty;
    }

    let url = body
        .get("results")
        .and_then(Value::as_array)
        .and_then(|results| results.get(pick))
        .and_then(|gif| gif.get("media"))
        .and_then(Value::as_array)
        .and_then(|media| media.first())
        .and_then(|media| media.get("gif"))
        .and_then(|gif| gif.get("url"))
        .and_then(Value::as_str);

    match url {
        Some(url) => Tenor::Gif(url.to_owned()),
        None => Tenor::Unavailable,
    }
}
