//! Autoplay: what plays when the queue runs out.
//!
//! YouTube keeps a "mix" (radio) of a video -- the watched video with the playlist
//! `RD<id>` of that same video, [`mix_url`]. When a server's queue is empty and autoplay
//! is on, the next song is taken from that mix, skipping the songs the server already
//! played so the queue does not go in circles. Repeat wins over autoplay, and autoplay
//! wins over auto-leave; a mix that cannot be read leaves the auto-leave decision to
//! [`advance`](crate::player::advance).
//!
//! [`mix_url`], [`video_id`] and [`pick_next`] are pure, so the choice is tested without
//! the sidecar.

use crate::ytdl::{YouTubeDl, YouTubeDlError, live, sidecar};
use std::collections::HashSet;
use url::Url;

/// How much of a mix is read: enough to find an unplayed song after 50 played ones
/// that mostly come from other mixes.
const MIX_ENTRIES: u32 = 25;

/// The mix URL of a video: the watched video with the `RD` playlist YouTube builds for it.
pub fn mix_url(video_id: &str) -> String {
    format!("https://www.youtube.com/watch?v={video_id}&list=RD{video_id}")
}

/// The video id in a YouTube URL, `None` for anything that is not one -- a radio stream, a
/// channel page, a link with no video in it.
pub fn video_id(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?;

    let id = match host {
        "youtu.be" => parsed.path_segments()?.next()?,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            &parsed.query_pairs().find(|(key, _)| key == "v")?.1
        }
        _ => return None,
    };

    (!id.is_empty()).then(|| id.to_owned())
}

/// The video ids of every song in `history`, the ones autoplay must not play again.
pub fn recent_ids<'a>(history: impl Iterator<Item = &'a YouTubeDl>) -> HashSet<String> {
    history.filter_map(|track| video_id(track.url())).collect()
}

/// The first entry of a mix whose video id is not in `recent`.
///
/// `recent` holds the ids already played, the seed itself included: a finished track is
/// remembered before its mix is read, so the video the mix was built from is not offered
/// back as the next song.
pub fn pick_next(entries: &[String], recent: &HashSet<String>) -> Option<String> {
    entries
        .iter()
        .find(|entry| video_id(entry).is_some_and(|id| !recent.contains(&id)))
        .cloned()
}

/// The next song from `seed`'s mix, or `None` when there is nothing to play: the seed is a
/// live stream, it has no video id, the mix cannot be read, or every song in it was played.
///
/// A song the mix offers has no requester, since nobody asked for it, so it can be skipped
/// by anyone.
pub async fn next(
    seed: &YouTubeDl,
    recent: &HashSet<String>,
) -> Result<Option<YouTubeDl>, YouTubeDlError> {
    // The seed's metadata is cached by the time a track ends, so this costs no extract.
    let metadata = seed.fetch_metadata().await?;

    if live::is_live(&metadata) {
        tracing::debug!("a live stream has no mix, so autoplay stops here");
        return Ok(None);
    }

    let source = metadata
        .webpage_url
        .as_deref()
        .unwrap_or(metadata.url.as_str());
    let Some(id) = video_id(source) else {
        tracing::info!(url = source, "the song has no video id, so there is no mix");
        return Ok(None);
    };

    let mix = mix_url(&id);
    // Only the start of the mix is read: it never ends, and its full listing takes ~30 s.
    let info = sidecar::extract_flat_first(&mix, MIX_ENTRIES).await?;
    let entries = entry_urls(&info);

    match pick_next(&entries, recent) {
        Some(url) => {
            tracing::info!(url, "autoplay picked the next song from the mix");
            Ok(Some(YouTubeDl::new(url)))
        }
        None => {
            tracing::info!(mix, "every song of the mix has been played");
            Ok(None)
        }
    }
}

/// The URLs a flat extract offers: the entries of a playlist, or the one video itself when
/// yt-dlp answers with a single entry.
fn entry_urls(info: &serde_json::Value) -> Vec<String> {
    let url_of = |entry: &serde_json::Value| {
        entry
            .get("url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };

    match info.get("entries").and_then(serde_json::Value::as_array) {
        Some(entries) => entries.iter().filter_map(url_of).collect(),
        None => url_of(info).into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::{mix_url, pick_next, recent_ids, video_id};
    use crate::ytdl::YouTubeDl;
    use std::collections::{HashSet, VecDeque};

    /// A YouTube mix is the watched video with the `RD` playlist of that video.
    #[test]
    fn a_mix_url_is_the_video_and_its_rd_playlist() {
        assert_eq!(
            mix_url("dQw4w9WgXcQ"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ"
        );
    }

    /// The id is read off the URL a track was queued with, in every shape YouTube uses, and
    /// a stream that is not a YouTube video has none.
    #[test]
    fn a_video_id_is_read_from_every_youtube_shape() {
        assert_eq!(
            video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            video_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=RDdQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            video_id("https://youtu.be/dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            video_id("https://music.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );

        assert_eq!(video_id("https://audio-lss.vov.vn/live/vov3.m3u8"), None);
        assert_eq!(video_id("https://den.vau"), None);
        assert_eq!(video_id("https://www.youtube.com/@LofiGirl/live"), None);
        assert_eq!(video_id("not a url"), None);
    }

    /// A server's played songs are remembered by video id, which is what a mix is compared
    /// against.
    #[test]
    fn the_played_songs_are_remembered_by_video_id() {
        let history = VecDeque::from([
            YouTubeDl::new("https://youtu.be/aaaaaaaaaaa"),
            YouTubeDl::new("https://www.youtube.com/watch?v=bbbbbbbbbbb"),
            // Not a YouTube video: it simply has no id to remember.
            YouTubeDl::new("https://audio-lss.vov.vn/live/vov3.m3u8"),
        ]);

        let recent = recent_ids(history.iter());

        assert_eq!(
            recent,
            HashSet::from(["aaaaaaaaaaa".to_owned(), "bbbbbbbbbbb".to_owned()])
        );
    }

    /// The first song of the mix that has not been played yet is the next one; a mix whose
    /// every song already played has nothing left.
    #[test]
    fn the_first_unplayed_song_of_the_mix_is_chosen() {
        let mix = vec![
            "https://www.youtube.com/watch?v=seedddddd1".to_owned(),
            "https://www.youtube.com/watch?v=bbbbbbbbbbb".to_owned(),
            "https://youtu.be/ccccccccccc".to_owned(),
        ];

        // The seed is in `recent`, because the finished song is remembered before its mix
        // is read -- and YouTube offers it back first.
        let recent = HashSet::from(["seedddddd1".to_owned(), "bbbbbbbbbbb".to_owned()]);

        assert_eq!(
            pick_next(&mix, &recent).as_deref(),
            Some("https://youtu.be/ccccccccccc"),
            "the played songs, the seed itself included, are skipped"
        );

        let played_out = HashSet::from([
            "seedddddd1".to_owned(),
            "bbbbbbbbbbb".to_owned(),
            "ccccccccccc".to_owned(),
        ]);

        assert_eq!(
            pick_next(&mix, &played_out),
            None,
            "every song of the mix has been played"
        );
    }

    /// An empty mix has nothing to play.
    #[test]
    fn an_empty_mix_has_no_next_song() {
        assert_eq!(pick_next(&[], &HashSet::new()), None);
    }
}
