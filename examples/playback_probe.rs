//! Times the bot's real YouTube path without Discord: search, extract, first audio, whole track.
//!
//! `cargo run --example playback_probe -- <output dir> "song one" "song two"`
use songbird::input::{Input, LiveInput};
use std::{
    io::{Read, Write},
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use turto::{
    deps::setup_ext_deps,
    models::config::YtdlpConfig,
    ytdl::{YouTubeDl, sidecar},
};

type Error = Box<dyn std::error::Error + Send + Sync>;
const FIRST: usize = 256 * 1024;

/// Reads the track like the voice driver would; returns when the first 256 KB had arrived.
async fn read_all(input: Input, out: PathBuf) -> Result<(Instant, usize), Error> {
    tokio::task::spawn_blocking(move || {
        let Input::Live(LiveInput::Wrapped(stream), _) = input else {
            return Err("unexpected input kind".into());
        };
        let (mut src, mut file) = (stream.input, std::fs::File::create(out)?);
        let (mut buf, mut total, mut first) = (vec![0; 65536], 0, None);
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            total += n;
            if total >= FIRST {
                first.get_or_insert_with(Instant::now);
            }
        }
        Ok((first.unwrap_or_else(Instant::now), total))
    })
    .await?
}

async fn song(n: usize, query: &str, dir: &std::path::Path) -> Result<f64, Error> {
    let start = Instant::now();
    let found = sidecar::extract(&format!("ytsearch1:{query}"), true).await?;
    let url = found["entries"][0]["url"]
        .as_str()
        .ok_or("no search result")?;
    let searched = start.elapsed().as_secs_f64();
    let track = YouTubeDl::new(url);
    let meta = track.fetch_metadata().await?;
    let extracted = start.elapsed().as_secs_f64();
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64();
    let ad_wait = meta.available_at.map_or(0.0, |at| at - now);
    let client = meta
        .url
        .split(['?', '&'])
        .find(|p| p.starts_with("c="))
        .unwrap_or("c=?");
    let (_, input) = track.play().await?;
    let (first, bytes) = read_all(input, dir.join(format!("song{n}.bin"))).await?;
    let first = (first - start).as_secs_f64();
    println!(
        "{query:36} search {searched:5.2}s extract {extracted:5.2}s FIRST {first:5.2}s whole {:5.2}s {bytes}/{:?}B {client} ad_wait {ad_wait:+.1}s {:?}",
        start.elapsed().as_secs_f64(),
        meta.filesize,
        meta.protocol,
    );
    Ok(first)
}

async fn run() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().ok_or("missing output dir")?);
    let queries: Vec<String> = args.collect();
    let mut times = Vec::new();
    for (n, query) in queries.iter().enumerate() {
        match song(n, query, &dir).await {
            Ok(first) => times.push(first),
            Err(err) => println!("{query:36} FAILED {err}"),
        }
    }
    times.sort_by(f64::total_cmp);
    if let (Some(min), Some(max)) = (times.first(), times.last()) {
        println!(
            "RESULT ok {}/{} search->first audio median {:.2}s ({min:.2}-{max:.2})",
            times.len(),
            queries.len(),
            times[times.len() / 2]
        );
    }
    // A queued song is prefetched while the previous one plays.
    let queued = YouTubeDl::new("https://www.youtube.com/watch?v=YQHsXMglC9A");
    queued.prefetch().await?;
    let start = Instant::now();
    let (_, input) = queued.play().await?;
    let (first, _) = read_all(input, dir.join("queued.bin")).await?;
    println!(
        "RESULT prefetched song: play->first audio {:.3}s",
        (first - start).as_secs_f64()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    tracing_subscriber::fmt()
        .with_env_filter("turto=warn,turto::ytdl=info")
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    let config = YtdlpConfig::default();
    let start = Instant::now();
    setup_ext_deps(&config).await?;
    println!("dependencies ready {:.1}s", start.elapsed().as_secs_f64());
    let start = Instant::now();
    sidecar::init(&config).await?;
    println!("sidecar ready {:.1}s", start.elapsed().as_secs_f64());
    let result = run().await;
    sidecar::shutdown().await;
    result
}
