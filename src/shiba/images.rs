//! Shiba's picture commands, ported from `pong`, `luvu` and `hugmeuwu` in `funny.py`.
//!
//! The pictures, the font, the anchor points, the sizes and the outlines are Shiba's own.
//! The drawing is pure: every function takes the two names and returns PNG bytes, so it
//! can be tested without Discord.

// `#[poise::command]` parses prefix arguments with a backtracking macro whose last
// branch always returns, so rustc reports code after it as unreachable. It is never.
#![allow(unreachable_code)]

use std::io::Cursor;

use ab_glyph::{Font, FontRef, OutlinedGlyph, PxScale, ScaleFont, point};
use image::error::{ParameterError, ParameterErrorKind};
use image::{ImageError, ImageFormat, Rgba, RgbaImage};
use poise::CreateReply;
use rand::RngExt;
use serenity::all::{CreateAllowedMentions, CreateAttachment};
use tracing::warn;

use super::{delete_invocation, resolve_name, say};
use crate::models::{alias::Context, error::CommandError};

/// Shiba's font, the very file the Python bot loads.
const FONT: &[u8] = include_bytes!("../../assets/Montserrat.ttf");

const BONK: &[u8] = include_bytes!("../../assets/meme/bonk.png");
const LUV: &[u8] = include_bytes!("../../assets/meme/luv.jpg");
const HUG1: &[u8] = include_bytes!("../../assets/meme/hug1.png");
const HUG2: &[u8] = include_bytes!("../../assets/meme/hug2.png");

/// The three laughing pictures `>kkk` posts, with the file name they keep.
const KKK: [(&[u8], &str); 3] = [
    (include_bytes!("../../assets/meme/kkk.jpg"), "kkk.jpg"),
    (include_bytes!("../../assets/meme/kkk2.jpg"), "kkk2.jpg"),
    (include_bytes!("../../assets/meme/kkk3.jpg"), "kkk3.jpg"),
];

/// The ink Shiba writes with.
const INK: Rgba<u8> = Rgba([0, 0, 0, 255]);

/// The outline around the ink.
const OUTLINE: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// Bonk whoever is named, with the caller under it.
pub fn bonk(author: &str, target: &str) -> Result<Vec<u8>, ImageError> {
    draw(
        BONK,
        &[
            Line {
                text: author,
                x: 30,
                y: 500,
                size: 50,
                stroke: 0,
                centred: false,
            },
            Line {
                text: target,
                x: 450,
                y: 20,
                size: 50,
                stroke: 0,
                centred: false,
            },
        ],
    )
}

/// Send a huge amount of love.
pub fn luv(author: &str, target: &str) -> Result<Vec<u8>, ImageError> {
    draw(
        LUV,
        &[
            Line {
                text: author,
                x: 170,
                y: 45,
                size: 50,
                stroke: 0,
                centred: true,
            },
            Line {
                text: target,
                x: 210,
                y: 195,
                size: 20,
                stroke: 2,
                centred: true,
            },
        ],
    )
}

/// The first of the two hug pictures, Shiba posts together.
pub fn hug1(author: &str, target: &str) -> Result<Vec<u8>, ImageError> {
    draw(
        HUG1,
        &[
            Line {
                text: author,
                x: 520,
                y: 600,
                size: 75,
                stroke: 6,
                centred: true,
            },
            Line {
                text: target,
                x: 700,
                y: 195,
                size: 60,
                stroke: 6,
                centred: true,
            },
        ],
    )
}

/// The second of the two hug pictures.
pub fn hug2(author: &str, target: &str) -> Result<Vec<u8>, ImageError> {
    draw(
        HUG2,
        &[
            Line {
                text: author,
                x: 460,
                y: 300,
                size: 75,
                stroke: 6,
                centred: true,
            },
            Line {
                text: target,
                x: 500,
                y: 750,
                size: 60,
                stroke: 6,
                centred: true,
            },
        ],
    )
}

/// Bonk whoever is named, or the caller.
#[poise::command(prefix_command, aliases("ponk", "bonk"))]
pub async fn pong(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let (author, target) = names(ctx, &typed.unwrap_or_default());

    let picture = drawn(move || bonk(&author, &target)).await?;
    post(ctx, "bonk.png", picture).await
}

/// Send a huge amount of love to whoever is named, or to the caller.
#[poise::command(prefix_command, aliases("luv", "sendluv"))]
pub async fn luvu(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let (author, target) = names(ctx, &typed.unwrap_or_default());

    say(
        ctx,
        &format!(
            "**{author}** đã gửi tình yêu siêu bự đến **{target}** đóooooo <:meow_xoadau:759037054431658036>"
        ),
    )
    .await?;

    let picture = drawn(move || luv(&author, &target)).await?;
    post(ctx, "luv.png", picture).await
}

/// Hug whoever is named, or the caller, with both of Shiba's hug pictures.
#[poise::command(prefix_command, aliases("hug", "sendhug"))]
pub async fn hugmeuwu(ctx: Context<'_>, #[rest] typed: Option<String>) -> Result<(), CommandError> {
    let (author, target) = names(ctx, &typed.unwrap_or_default());

    say(
        ctx,
        &format!(
            "**{author}** đã gửi một cái ôm đến **{target}** đóooooo <:meow_lovelybutt:759037054507810838>"
        ),
    )
    .await?;

    // Each drawing takes its own names, so the second one is not left without any.
    let sender = author.clone();
    let receiver = target.clone();

    let first = drawn(move || hug1(&sender, &receiver)).await?;
    post(ctx, "hug1.png", first).await?;

    let second = drawn(move || hug2(&author, &target)).await?;
    post(ctx, "hug2.png", second).await
}

/// Laugh, with one of Shiba's laughing pictures.
#[poise::command(prefix_command)]
pub async fn kkk(ctx: Context<'_>) -> Result<(), CommandError> {
    let laughs = {
        let mut rng = rand::rng();
        rng.random_range(3..=10)
    };

    // Shiba picks the picture from how hard it laughed: up to five laughs is the first
    // one, six to eight the second, and nine or ten the last.
    let choice = match laughs {
        ..=5 => 0,
        6..=8 => 1,
        _ => 2,
    };

    say(ctx, &format!("*{}*", "ka".repeat(laughs))).await?;
    post(ctx, KKK[choice].1, KKK[choice].0.to_vec()).await?;

    delete_invocation(ctx).await;

    Ok(())
}

/// The two names Shiba writes on a picture: the sender and the receiver.
///
/// With nobody named, the sender is Shiba itself and the receiver is the caller.
fn names(ctx: Context<'_>, typed: &str) -> (String, String) {
    let author = ctx.author().name.to_owned();

    if typed.is_empty() {
        ("Shiba Bot".to_owned(), author)
    } else {
        (author, resolve_name(ctx, typed))
    }
}

/// Draw on a blocking thread, so the drawing does not hold up the Discord tasks.
async fn drawn(
    picture: impl FnOnce() -> Result<Vec<u8>, ImageError> + Send + 'static,
) -> Result<Vec<u8>, CommandError> {
    let ok = tokio::task::spawn_blocking(picture)
        .await
        .map_err(|error| {
            warn!(error = ?error, "the drawing task failed");
            CommandError::InvalidOperation { cause: "picture" }
        })?;

    ok.map_err(|error| {
        warn!(error = ?error, "the picture could not be drawn");
        CommandError::InvalidOperation { cause: "picture" }
    })
}

/// Post a picture Shiba drew, straight from memory and with nobody pinged.
async fn post(ctx: Context<'_>, name: &str, picture: Vec<u8>) -> Result<(), CommandError> {
    ctx.send(
        CreateReply::default()
            .attachment(CreateAttachment::bytes(picture, name.to_owned()))
            .allowed_mentions(CreateAllowedMentions::new()),
    )
    .await?;

    Ok(())
}

/// One line of text on a picture.
struct Line<'a> {
    /// The text, exactly as resolved.
    text: &'a str,
    /// Where the line is anchored.
    x: i32,
    y: i32,
    /// The font size in pixels.
    size: u32,
    /// How far the outline reaches, in pixels; `0` leaves the line unoutlined.
    stroke: u32,
    /// `true` centres the line on the anchor, `false` puts its first corner there.
    centred: bool,
}

/// Draw every line onto the picture and return it as PNG bytes.
fn draw(base: &[u8], lines: &[Line<'_>]) -> Result<Vec<u8>, ImageError> {
    let mut picture = image::load_from_memory(base)?.to_rgba8();
    let font = FontRef::try_from_slice(FONT).map_err(|_| {
        ImageError::Parameter(ParameterError::from_kind(ParameterErrorKind::Generic(
            "the font could not be read".to_owned(),
        )))
    })?;

    for line in lines {
        let scale = font.as_scaled(line.size as f32);
        let glyphs = line
            .text
            .chars()
            .map(|letter| scale.glyph_id(letter))
            .collect::<Vec<_>>();

        // An anchored line is centred on the point; a plain one starts at it.
        let advance = glyphs.iter().map(|id| scale.h_advance(*id)).sum::<f32>();
        let mut pen = if line.centred {
            line.x as f32 - advance / 2.0
        } else {
            line.x as f32
        };

        // `mm` puts the middle of the letters on the point, `la` puts the ascender
        // line on it, and the baseline sits under both.
        let baseline = if line.centred {
            line.y as f32 + (scale.ascent() + scale.descent()) / 2.0
        } else {
            line.y as f32 + scale.ascent()
        };

        for id in &glyphs {
            let glyph =
                id.with_scale_and_position(PxScale::from(line.size as f32), point(pen, baseline));
            pen += scale.h_advance(*id);

            let Some(outlined) = font.outline_glyph(glyph) else {
                continue;
            };

            if line.stroke == 0 {
                stamp(&mut picture, &outlined, INK, 0, 0);
                continue;
            }

            // The outline is the text again at every offset within the stroke.
            let reach = line.stroke as i32;
            for dx in -reach..=reach {
                for dy in -reach..=reach {
                    stamp(&mut picture, &outlined, OUTLINE, dx, dy);
                }
            }
            stamp(&mut picture, &outlined, INK, 0, 0);
        }
    }

    let mut png = Cursor::new(Vec::new());
    picture.write_to(&mut png, ImageFormat::Png)?;

    Ok(png.into_inner())
}

/// Write one outlined glyph into the picture, `dx` and `dy` pixels from where it lands.
fn stamp(picture: &mut RgbaImage, glyph: &OutlinedGlyph, colour: Rgba<u8>, dx: i32, dy: i32) {
    let bounds = glyph.px_bounds();
    let left = bounds.min.x.floor() as i32 + dx;
    let top = bounds.min.y.floor() as i32 + dy;

    glyph.draw(|x, y, coverage| {
        let (x, y) = (left + x as i32, top + y as i32);
        if x < 0 || y < 0 || x >= picture.width() as i32 || y >= picture.height() as i32 {
            return;
        }
        blend(picture.get_pixel_mut(x as u32, y as u32), colour, coverage);
    });
}

/// Composite `coverage` of `colour` over the pixel.
fn blend(pixel: &mut Rgba<u8>, colour: Rgba<u8>, coverage: f32) {
    let alpha = coverage.clamp(0.0, 1.0) * colour[3] as f32 / 255.0;
    if alpha <= 0.0 {
        return;
    }

    for channel in 0..4 {
        let over = colour[channel] as f32 * alpha + pixel[channel] as f32 * (1.0 - alpha);
        pixel[channel] = over.round().clamp(0.0, 255.0) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the picture is made of, so a drawn picture can be compared with the file.
    fn pixels(bytes: &[u8]) -> RgbaImage {
        image::load_from_memory(bytes)
            .expect("the picture loads")
            .to_rgba8()
    }

    /// The signature every PNG starts with.
    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

    /// Every drawn picture keeps the size of its source, is a PNG, and is not the file.
    #[test]
    fn every_picture_keeps_its_source_size_and_changes() {
        let drawn = [
            (BONK, bonk("Tâm Ngọc", "Đặng").expect("bonk draws")),
            (LUV, luv("Shiba Bot", "Đặng").expect("luv draws")),
            (HUG1, hug1("Tâm Ngọc", "Đặng").expect("hug1 draws")),
            (HUG2, hug2("Tâm Ngọc", "Đặng").expect("hug2 draws")),
        ];

        for (source, picture) in drawn {
            assert_eq!(&picture[..8], &PNG[..], "the picture is a PNG");
            assert_eq!(
                pixels(source).dimensions(),
                pixels(&picture).dimensions(),
                "the picture keeps the size of the file it was drawn on"
            );
            assert_ne!(
                pixels(source).into_raw(),
                pixels(&picture).into_raw(),
                "the drawing is visible"
            );
        }
    }

    /// A name far longer than the picture is drawn off its edge instead of panicking.
    #[test]
    fn a_very_long_name_does_not_panic() {
        let long = "Tâm".repeat(34);
        assert_eq!(long.chars().count(), 102);

        for picture in [
            bonk("Shiba Bot", &long).expect("bonk draws"),
            luv("Shiba Bot", &long).expect("luv draws"),
            hug1("Shiba Bot", &long).expect("hug1 draws"),
            hug2("Shiba Bot", &long).expect("hug2 draws"),
        ] {
            assert_eq!(&picture[..8], &PNG[..], "the picture is a PNG");
        }
    }

    /// An empty name still draws, the way the pictures come out when nobody is named.
    #[test]
    fn an_empty_name_draws() {
        assert!(bonk("Shiba Bot", "").is_ok());
    }
}
