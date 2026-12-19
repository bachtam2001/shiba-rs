//! Shiba's Reddit commands, ported from `funny.py`: `>meme` and `>mademeuwu`.
//!
//! Reddit is called with its own API rather than `praw`: a token from
//! `https://www.reddit.com/api/v1/access_token`, then the top posts of the week of a
//! community. The keys are never logged.

use rand::RngExt;
use rand::seq::IndexedRandom;
use serde_json::Value;
use tracing::warn;

use crate::models::{alias::Context, error::CommandError};

use super::say;

/// Where a Reddit token comes from.
const ACCESS_TOKEN: &str = "https://www.reddit.com/api/v1/access_token";

/// The User-Agent Reddit asks every API call to carry.
const USER_AGENT: &str = "discord:shiba-rs:v1";

/// What Shiba says when the keys are missing or Reddit gives nothing back.
const REDDIT_DOWN: &str =
    "Reddit đang chịu lỗi rồi ba ơi, thử lại sau <:pepe_suicide:758735705882361887>";

/// The communities `>meme` picks from.
const MEME_COMMUNITIES: &[&str] = &[
    "memes",
    "dankmemes",
    "HolUp",
    "me_irl",
    "Whatcouldgowrong",
    "HistoryMemes",
];

/// The communities `>mademeuwu` picks from.
const WHOLESOME_COMMUNITIES: &[&str] = &["aww", "wholesomegifs", "Eyebleach", "MadeMeSmile"];

/// Pick a picture of a top post: stickied posts and videos are left out, so only an
/// `https://i.` url can come back.
pub fn pick_image(body: &Value, rng: &mut impl RngExt) -> Option<String> {
    let pictures: Vec<&str> = body
        .get("data")?
        .get("children")?
        .as_array()?
        .iter()
        .filter_map(|post| post.get("data"))
        .filter(|post| post.get("stickied").and_then(Value::as_bool) != Some(true))
        .filter_map(|post| post.get("url").and_then(Value::as_str))
        .filter(|url| url.starts_with("https://i."))
        .collect();

    pictures.choose(rng).map(|url| (*url).to_owned())
}

/// Post a top picture of a random meme community.
#[poise::command(prefix_command)]
pub async fn meme(ctx: Context<'_>) -> Result<(), CommandError> {
    post_top_image(
        ctx,
        MEME_COMMUNITIES,
        "Hể í yỏu mêm <:meo_phecan:772700153806716928>",
    )
    .await
}

/// Post a top picture of a random wholesome community.
#[poise::command(prefix_command)]
pub async fn mademeuwu(ctx: Context<'_>) -> Result<(), CommandError> {
    post_top_image(
        ctx,
        WHOLESOME_COMMUNITIES,
        "Nè, vui lên đi, bitch <:meow_lovelybutt:759037054507810838>",
    )
    .await
}

/// Say the introduction, then post one top picture of a random community.
async fn post_top_image(
    ctx: Context<'_>,
    communities: &[&str],
    intro: &str,
) -> Result<(), CommandError> {
    say(ctx, intro).await?;

    let community = {
        let mut rng = rand::rng();
        communities.choose(&mut rng).copied()
    };
    let community = community.unwrap_or_default();

    match top_image(community).await {
        Some(url) => say(ctx, &url).await,
        None => say(ctx, REDDIT_DOWN).await,
    }
}

/// One top picture of a community: the token, the top posts and the pick.
async fn top_image(community: &str) -> Option<String> {
    let (client_id, secret) = reddit_keys()?;
    let token = access_token(&client_id, &secret).await?;
    let body = top_posts(community, &token).await?;

    // The random source is created after the last call, so the future stays `Send`.
    let mut rng = rand::rng();
    pick_image(&body, &mut rng)
}

/// The keys of the Reddit application, `None` when either of them is missing.
fn reddit_keys() -> Option<(String, String)> {
    let key = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };

    Some((key("REDDIT_CLIENT_ID")?, key("REDDIT_CLIENT_SECRET")?))
}

/// A token for the OAuth endpoints.
async fn access_token(client_id: &str, secret: &str) -> Option<String> {
    let response = crate::utils::get_http_client()
        .post(ACCESS_TOKEN)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .basic_auth(client_id, Some(secret))
        .form(&[("grant_type", "client_credentials")])
        .send()
        .await
        .inspect_err(|error| warn!(error = ?error, "the Reddit token request failed"));

    let body: Value = response
        .ok()?
        .json()
        .await
        .inspect_err(|error| warn!(error = ?error, "the Reddit token answer was not JSON"))
        .ok()?;

    body.get("access_token")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// The top posts of the week of a community.
async fn top_posts(community: &str, token: &str) -> Option<Value> {
    let response = crate::utils::get_http_client()
        .get(format!("https://oauth.reddit.com/r/{community}/top"))
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .bearer_auth(token)
        .query(&[("t", "week"), ("limit", "50")])
        .send()
        .await
        .inspect_err(|error| warn!(error = ?error, community, "the Reddit top request failed"));

    let body: Value = response
        .ok()?
        .json()
        .await
        .inspect_err(|error| warn!(error = ?error, community, "the Reddit answer was not JSON"))
        .ok()?;

    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_picture_posts_are_picked() {
        let body = json!({
            "data": { "children": [
                { "data": { "stickied": true, "url": "https://i.redd.it/sticky.png" } },
                { "data": { "stickied": false, "url": "https://i.redd.it/one.png" } },
                { "data": { "stickied": false, "url": "https://v.redd.it/clip.mp4" } },
                { "data": { "url": "https://i.redd.it/two.png" } },
                { "data": { "stickied": false, "url": "https://example.com/pic.png" } },
            ] },
        });

        let mut rng = rand::rng();
        for _ in 0..50 {
            let url = pick_image(&body, &mut rng).expect("two pictures are on offer");
            assert!(url.starts_with("https://i."), "{url}");
            assert!(
                url == "https://i.redd.it/one.png" || url == "https://i.redd.it/two.png",
                "{url}"
            );
        }

        let stickied = json!({
            "data": { "children": [ { "data": { "stickied": true, "url": "https://i.redd.it/s.png" } } ] },
        });
        assert_eq!(pick_image(&stickied, &mut rng), None);

        let videos = json!({
            "data": { "children": [ { "data": { "stickied": false, "url": "https://v.redd.it/c.mp4" } } ] },
        });
        assert_eq!(pick_image(&videos, &mut rng), None);

        assert_eq!(pick_image(&json!({}), &mut rng), None);
    }
}
