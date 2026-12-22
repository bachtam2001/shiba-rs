//! Live sources: a stream that has no length and cannot be demuxed by symphonia.
//!
//! A YouTube live stream and an HLS radio station (VOV, or any public `.m3u8`) both
//! arrive as MPEG-TS, which symphonia has no reader for, and neither has a duration.
//! ffmpeg turns them into something playable: it fetches the stream with reconnects,
//! throws the video away and decodes the audio to raw PCM on stdout, which songbird's
//! raw-PCM container carries through.
//!
//! The child process is owned by that stream, so it dies with it: skipping a live track,
//! leaving, or dropping the `Input` leaves no ffmpeg behind.
//!
//! ffmpeg is what an audio effect rides on, and what a live source is decoded through:
//! an ordinary video is fetched as bytes and decoded by symphonia, while a track played
//! with effects has its bytes piped into ffmpeg's stdin.

use super::YouTubeDlMetadata;
use songbird::input::{AudioStream, Input, LiveInput};
use std::{
    io::{Read, Seek, SeekFrom},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};
use symphonia::core::io::MediaSource;

/// Sample rate and channel count every live source is decoded to. Matches what the voice
/// driver plays at, so nothing is resampled afterwards.
pub(super) const SAMPLE_RATE: u32 = 48_000;
pub(super) const CHANNELS: u32 = 2;

/// The marker songbird's raw-PCM reader probes for, then the rate and the channel count
/// as little-endian `u32`s. The audio behind it is little-endian `f32` samples.
const MAGIC: &[u8; 8] = b"SbirdRaw";

/// How much of ffmpeg's stdout is read at a time.
const READ_CHUNK: usize = 64 * 1024;

/// 0.1 s of ffmpeg's output, and how many of those are read ahead of playback: 5 s, enough
/// to ride out a dropped connection or a slow HLS segment.
const BUFFER_CHUNK: usize = 19_200;
const BUFFER_CHUNKS: usize = 50;

/// One voice frame: a read that waits longer than this is heard as a gap.
const FRAME: Duration = Duration::from_millis(20);

/// The yt-dlp format a live stream is extracted with.
///
/// The default audio-first selector falls back to a muxed variant on a live stream, which
/// is video the ffmpeg path throws away, so the cheapest format that has audio is asked
/// for instead.
pub(super) const LIVE_FORMAT: &str = "worst[acodec!=none]";

/// What can go wrong before a live source is playing.
#[derive(Debug, thiserror::Error)]
pub enum LiveError {
    /// ffmpeg is not on PATH. Only live sources need it, so every other track is
    /// unaffected.
    #[error("ffmpeg is not installed")]
    NoFfmpeg,

    /// ffmpeg could not be started.
    #[error("failed to start ffmpeg: {0}")]
    Spawn(#[source] std::io::Error),
}

/// Is this extract a stream that never ends?
///
/// yt-dlp flags a live stream itself. A public HLS playlist carries no such flag, so
/// there the shape decides it: an m3u8 with no duration is a radio stream, while an m3u8
/// with one is a recording.
/// A readable name for a live source. yt-dlp appends ` YYYY-MM-DD HH:MM` to every live
/// title and names a bare `.m3u8` "playlist"; those fall back to the URL's file name
/// (`vov3` for `.../live/vov3.m3u8`) or its last directory (`gthn` for `.../gthn/playlist.m3u8`).
pub fn live_name(title: Option<&str>, url: &str) -> String {
    let title = title.unwrap_or_default();
    let title = match title.rsplit_once(' ') {
        Some((head, time)) if time.len() == 5 && time.as_bytes()[2] == b':' => head
            .rsplit_once(' ')
            .filter(|(_, date)| date.len() == 10 && date.as_bytes()[4] == b'-')
            .map_or(title, |(name, _)| name),
        _ => title,
    }
    .trim();
    if !title.is_empty() && title != "playlist" {
        return title.to_owned();
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let mut parts = path.trim_end_matches('/').rsplit('/');
    let stem = |part: &str| part.split('.').next().unwrap_or(part).to_owned();
    match parts.next().map(stem) {
        Some(file) if !file.is_empty() && file != "playlist" && file != "index" => file,
        _ => parts.next().map(stem).unwrap_or_else(|| url.to_owned()),
    }
}

#[cfg(test)]
mod live_name_tests {
    use super::live_name;

    #[test]
    fn live_name_drops_the_date_stamp_and_falls_back_to_the_url() {
        assert_eq!(
            live_name(
                Some("christmas lofi radio 2026-12-19 01:22"),
                "https://youtube.com/x"
            ),
            "christmas lofi radio"
        );
        assert_eq!(
            live_name(
                Some("vov3 2026-12-19 01:20"),
                "https://audio-lss.vov.vn/live/vov3.m3u8"
            ),
            "vov3"
        );
        assert_eq!(
            live_name(
                Some("playlist 2026-12-19 01:21"),
                "https://play.vovgiaothong.vn/live/gthn/playlist.m3u8"
            ),
            "gthn"
        );
        assert_eq!(
            live_name(None, "https://audio-lss.vov.vn/live/vov1.m3u8?token=1"),
            "vov1"
        );
        assert_eq!(live_name(Some("Song 12:30"), "https://x/y"), "Song 12:30");
    }
}

pub fn is_live(meta: &YouTubeDlMetadata) -> bool {
    if meta.is_live == Some(true) {
        return true;
    }

    meta.protocol
        .as_deref()
        .is_some_and(|protocol| protocol.starts_with("m3u8"))
        && meta.duration.is_none()
}

/// Is ffmpeg on PATH, so a live source could be played at all?
pub fn ffmpeg_available() -> bool {
    which::which("ffmpeg").is_ok()
}

/// The command line ffmpeg runs for one live source.
///
/// Reconnects are on because a live stream drops -- an HLS playlist or a googlevideo
/// connection ends, and without them the audio stops for good. The output is stereo
/// 48 kHz s16 PCM on stdout, which [`PcmSource`] carries into songbird. An audio effect
/// rides on the same arguments through [`live_args_with_chain`].
pub fn ffmpeg_args(url: &str, headers: &[(String, String)]) -> Vec<String> {
    ffmpeg_args_inner(url, headers, None)
}

/// The live command line with an audio filter chain on it, right in front of the PCM
/// output.
pub(super) fn live_args_with_chain(
    url: &str,
    headers: &[(String, String)],
    chain: &str,
) -> Vec<String> {
    ffmpeg_args_inner(url, headers, Some(chain))
}

fn ffmpeg_args_inner(url: &str, headers: &[(String, String)], chain: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        "-reconnect".to_owned(),
        "1".to_owned(),
        "-reconnect_streamed".to_owned(),
        "1".to_owned(),
        "-reconnect_delay_max".to_owned(),
        "5".to_owned(),
    ];

    if !headers.is_empty() {
        // yt-dlp hands over the headers the signed URL needs (User-Agent, Referer,
        // cookies); ffmpeg takes them as one CRLF-separated argument.
        let joined = headers
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\r\n");
        args.push("-headers".to_owned());
        args.push(joined);
    }

    args.push("-i".to_owned());
    args.push(url.to_owned());
    args.extend(output_args(chain));

    args
}

/// The end every ffmpeg path shares: the video thrown away, and the audio out as stereo
/// 48 kHz s16 PCM on stdout. An effect is `-af <chain>` just before it.
fn output_args(chain: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec!["-vn".to_owned()];

    if let Some(chain) = chain {
        args.push("-af".to_owned());
        args.push(chain.to_owned());
    }

    for arg in ["-f", "s16le", "-ar", "48000", "-ac", "2", "pipe:1"] {
        args.push(arg.to_owned());
    }

    args
}

/// Start one live source: an `Input` of raw PCM decoded by ffmpeg, 48 kHz stereo.
///
/// The bytes are never written anywhere -- ffmpeg's stdout *is* the stream, and the
/// process is killed when that stream is dropped.
pub async fn play_live(meta: &YouTubeDlMetadata) -> Result<Input, LiveError> {
    if !ffmpeg_available() {
        return Err(LiveError::NoFfmpeg);
    }

    start_ffmpeg(ffmpeg_args(&meta.url, &sorted_headers(meta)))
}

/// Start one live source with an audio filter chain on it.
///
/// A live stream has no position to start from, so the chain is applied to whatever the
/// stream is carrying when it is turned on.
pub(super) async fn play_live_filtered(
    meta: &YouTubeDlMetadata,
    chain: &str,
) -> Result<Input, LiveError> {
    if !ffmpeg_available() {
        return Err(LiveError::NoFfmpeg);
    }

    start_ffmpeg(live_args_with_chain(
        &meta.url,
        &sorted_headers(meta),
        chain,
    ))
}

/// Start ffmpeg on the given command line and wrap its stdout for songbird.
fn start_ffmpeg(args: Vec<String>) -> Result<Input, LiveError> {
    tracing::debug!(arg_count = args.len(), "starting ffmpeg");

    let child = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // `-loglevel error` keeps it quiet; anything it does say belongs in the log.
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(LiveError::Spawn)?;

    Ok(Input::Live(
        LiveInput::Raw(AudioStream {
            input: Box::new(PcmSource::new(child).read_ahead()),
        }),
        None,
    ))
}

/// Start a track whose bytes arrive on ffmpeg's stdin, with a filter chain on them.
///
/// The ordinary path hands symphonia the file's bytes and lets it demux them; with an
/// effect on, ffmpeg decodes them instead, so the tail file is piped into ffmpeg and its
/// stdout is what songbird plays. `start` is a position in the *source*: a pipe cannot be
/// seeked, so [`piped_args`] puts `-ss` behind `-i` and ffmpeg decodes past it.
pub(super) fn play_piped(
    tail: &super::tail::TailHandle,
    chain: &str,
    start: f64,
) -> Result<Input, LiveError> {
    if !ffmpeg_available() {
        return Err(LiveError::NoFfmpeg);
    }

    let args = piped_args(chain, start);

    let mut child = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(LiveError::Spawn)?;

    let stdin = child
        .stdin
        .take()
        .expect("ffmpeg was spawned with a piped stdin");

    let source = PcmSource::new(child);

    // The pump owns the reader and the pipe, and ends when the download does, when the
    // pipe breaks, or when the `Input` below is dropped and takes ffmpeg with it.
    tail.feed_stdin(stdin, source.alive())
        .map_err(LiveError::Spawn)?;

    Ok(Input::Live(
        LiveInput::Raw(AudioStream {
            input: Box::new(source),
        }),
        None,
    ))
}

/// The command line for a track piped in on stdin, with a filter chain on it.
///
/// `-ss` sits behind `-i` because a pipe cannot be seeked: ffmpeg decodes from the top of
/// the pipe and discards up to the position. The position is the source's own, so what a
/// listener has heard maps onto it through
/// [`source_position`](crate::player::filters::source_position).
pub(super) fn piped_args(chain: &str, start: f64) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-hide_banner".to_owned(),
        "-loglevel".to_owned(),
        "error".to_owned(),
        // Before `-i`: an input option, a position in the source, which is what
        // `source_position` gives. After `-i` it would be output (post-filter) time and
        // overshoot by the rate of speed, nightcore and vaporwave.
        "-ss".to_owned(),
        format!("{start:.3}"),
        "-i".to_owned(),
        "pipe:0".to_owned(),
        "-af".to_owned(),
        chain.to_owned(),
    ];

    args.extend(output_args(None));

    args
}

/// The metadata's headers as ordered pairs: a `HashMap` iterates in a random order, and
/// the command line should not change between two runs of the same source.
fn sorted_headers(meta: &YouTubeDlMetadata) -> Vec<(String, String)> {
    let mut pairs = meta
        .http_headers
        .as_ref()
        .map(|headers| {
            headers
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    pairs.sort();
    pairs
}

/// ffmpeg's s16le stdout, presented to songbird as its raw-PCM container.
///
/// The 16-byte header is queued as ordinary bytes, so symphonia's probe finds the marker
/// at the start of the stream and everything behind it is samples: s16 pairs read from
/// the pipe, widened to `f32` in [-1, 1]. The stream is neither seekable nor of a known
/// length -- a live source has neither.
pub(super) struct PcmSource {
    /// Kept only so the child dies with the stream.
    child: Option<Child>,
    /// Whether the process behind it is still there. Cleared when it dies, so whatever is
    /// feeding its stdin -- a tail pump on a blocking thread -- stops instead of waiting
    /// for a download nobody will listen to.
    alive: Arc<AtomicBool>,
    /// ffmpeg's stdout. A test can hand over any reader instead.
    reader: Box<dyn Read + Send + Sync>,
    /// Converted bytes waiting to be read out.
    pending: std::collections::VecDeque<u8>,
    /// One s16 byte left over by a read that ended inside a frame.
    held: Option<u8>,
}

impl PcmSource {
    pub(super) fn new(child: Child) -> Self {
        let mut child = child;
        let stdout = child
            .stdout
            .take()
            .expect("ffmpeg was spawned with a piped stdout");

        Self {
            child: Some(child),
            alive: Arc::new(AtomicBool::new(true)),
            reader: Box::new(stdout),
            pending: header().to_vec().into(),
            held: None,
        }
    }

    /// Read ffmpeg on its own thread, [`BUFFER_CHUNKS`] ahead of playback.
    fn read_ahead(mut self) -> Self {
        let pipe = std::mem::replace(&mut self.reader, Box::new(std::io::empty()));
        self.reader = Box::new(ReadAhead::new(pipe));
        self
    }

    /// The flag cleared when the process dies, to hand to whatever feeds its stdin.
    pub(super) fn alive(&self) -> Arc<AtomicBool> {
        self.alive.clone()
    }

    /// The same source over an arbitrary reader, with the container header in front.
    #[cfg(test)]
    fn over(reader: Box<dyn Read + Send + Sync>) -> Self {
        Self {
            child: None,
            alive: Arc::new(AtomicBool::new(true)),
            reader,
            pending: header().to_vec().into(),
            held: None,
        }
    }

    /// Read and convert until `pending` holds audio. Returns whether the stream ended:
    /// a read that stopped inside a frame leaves a byte behind and yields nothing yet.
    fn fill(&mut self) -> std::io::Result<bool> {
        let mut raw = [0u8; READ_CHUNK];
        let read = self.reader.read(&mut raw)?;
        if read == 0 {
            // ffmpeg ended: there is no more audio, and the track ends with it.
            return Ok(true);
        }

        let mut bytes = Vec::with_capacity(read + 1);
        if let Some(held) = self.held.take() {
            bytes.push(held);
        }
        bytes.extend_from_slice(&raw[..read]);

        // A frame is two bytes and a read may end inside one.
        let paired = bytes.len() / 2 * 2;
        self.held = (bytes.len() > paired).then(|| bytes[paired]);
        bytes.truncate(paired);

        for frame in bytes.as_chunks::<2>().0 {
            let sample = i16::from_le_bytes(*frame) as f32 / 32768.0;
            self.pending.extend(sample.to_le_bytes());
        }

        Ok(false)
    }
}

impl Read for PcmSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        while !buf.is_empty() && self.pending.is_empty() {
            if self.fill()? {
                // Nothing left in the pipe: a clean end of stream.
                return Ok(0);
            }
        }

        let count = buf.len().min(self.pending.len());
        for (target, byte) in buf[..count].iter_mut().zip(self.pending.drain(..count)) {
            *target = byte;
        }

        Ok(count)
    }
}

impl Seek for PcmSource {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Err(std::io::Error::other(
            "a live stream has no position to seek to",
        ))
    }
}

impl MediaSource for PcmSource {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        // A live stream is never as long as itself.
        None
    }
}

impl Drop for PcmSource {
    /// No orphan process: the stream dying -- skipped, stopped, left, replaced -- takes
    /// ffmpeg with it. The child is waited for after the kill, so it is reaped and not left
    /// as a zombie that keeps its pipes and its share of the process table.
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);

        if let Some(child) = self.child.as_mut() {
            reap(child);
        }
    }
}

/// A reader drained by its own thread into a bounded buffer, so a stall in the source is not
/// a stall in playback. The thread ends with the source, or once this is dropped.
struct ReadAhead {
    /// Behind a mutex only because a [`MediaSource`] has to be `Sync`.
    chunks: Mutex<Receiver<std::io::Result<Vec<u8>>>>,
    current: std::io::Cursor<Vec<u8>>,
    /// Whether anything has played yet: the wait for the first chunk is not a gap.
    started: bool,
}

impl ReadAhead {
    fn new(mut source: Box<dyn Read + Send + Sync>) -> Self {
        let (sender, chunks) = sync_channel(BUFFER_CHUNKS);

        std::thread::spawn(move || {
            loop {
                let mut chunk = Vec::with_capacity(BUFFER_CHUNK);
                let read = source
                    .by_ref()
                    .take(BUFFER_CHUNK as u64)
                    .read_to_end(&mut chunk);
                let ended = !matches!(read, Ok(count) if count > 0);

                if (!chunk.is_empty() && sender.send(Ok(chunk)).is_err()) || ended {
                    if let Err(err) = read {
                        let _ = sender.send(Err(err));
                    }
                    return;
                }
            }
        });

        Self {
            chunks: Mutex::new(chunks),
            current: std::io::Cursor::default(),
            started: false,
        }
    }
}

impl Read for ReadAhead {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.current.read(buf)?;
        if read > 0 || buf.is_empty() {
            return Ok(read);
        }

        let chunks = self.chunks.get_mut().expect("nothing ever locks it");
        let next = match chunks.try_recv() {
            Err(TryRecvError::Empty) => {
                let dry = Instant::now();
                let next = chunks.recv().ok();
                let waited = dry.elapsed();
                if self.started && next.is_some() && waited > FRAME {
                    tracing::warn!(
                        gap_ms = waited.as_millis() as u64,
                        "live audio buffer ran dry; the listener heard a gap"
                    );
                }
                next
            }
            next => next.ok(),
        };

        // The thread is gone: the source ended.
        let Some(chunk) = next else { return Ok(0) };
        self.current = std::io::Cursor::new(chunk?);
        self.started = true;
        self.current.read(buf)
    }
}

/// Kill the process behind a stream and wait for it, so the kill is not left in the process
/// table as a zombie.
fn reap(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn header() -> [u8; 16] {
    let mut header = [0u8; 16];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    header[12..16].copy_from_slice(&CHANNELS.to_le_bytes());
    header
}

#[cfg(test)]
mod tests {
    use crate::ytdl::YouTubeDlMetadata;
    use serde_json::json;
    use songbird::input::{AudioStream, Input, LiveInput};
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use crate::deps::{bun::setup_bun, uv::setup_uv};
    use crate::models::config::YtdlpConfig;
    use crate::player::filters::{Effect, Filters, ffmpeg_chain};
    use crate::ytdl::{YouTubeDl, sidecar};

    use super::{PcmSource, ffmpeg_args, is_live, live_args_with_chain, piped_args, play_live};

    /// A song that has been up for years: the track the ignored playback test plays.
    const SONG: &str = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";

    /// VOV3, measured 2026-12-19: an MPEG-TS HLS radio stream with no duration.
    const VOV3: &str = "https://audio-lss.vov.vn/live/vov3.m3u8";

    /// A frame counts as not silence when either channel is above this.
    const SILENCE: f32 = 0.001;

    fn meta(value: serde_json::Value) -> YouTubeDlMetadata {
        serde_json::from_value(value).expect("the fixture is a metadata dict")
    }

    /// A finished YouTube video: has a duration, is not flagged live.
    #[test]
    fn a_vod_is_not_live() {
        let vod = meta(json!({
            "url": "https://googlevideo.com/videoplayback",
            "webpage_url": "https://www.youtube.com/watch?v=abc",
            "protocol": "https",
            "duration": 213.4,
            "title": "Queen: Bohemian Rhapsody",
        }));

        assert!(!is_live(&vod));
    }

    /// A YouTube live stream: yt-dlp flags it, and it has no length.
    #[test]
    fn a_youtube_live_is_live() {
        let live = meta(json!({
            "url": "https://googlevideo.com/live",
            "webpage_url": "https://www.youtube.com/@LofiGirl/live",
            "protocol": "https",
            "is_live": true,
            "duration": null,
            "title": "lofi girl",
        }));

        assert!(is_live(&live));
    }

    /// A radio station behind HLS: no `is_live` flag, but an m3u8 with no duration.
    #[test]
    fn an_hls_radio_is_live() {
        let radio = meta(json!({"url": VOV3, "protocol": "m3u8", "duration": null}));

        assert!(is_live(&radio));

        // A recording served by HLS does have a length, so it is not live.
        let recording = meta(json!({"url": VOV3, "protocol": "m3u8", "duration": 1800.0}));
        assert!(!is_live(&recording));
    }

    /// The exact command line: reconnects, the resolved URL, and stereo 48 kHz s16 on
    /// stdout. Task 15 puts its filter chain on the same arguments.
    #[test]
    fn ffmpeg_args_without_headers() {
        assert_eq!(
            ffmpeg_args(VOV3, &[]),
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
                "-i",
                VOV3,
                "-vn",
                "-f",
                "s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "pipe:1",
            ]
        );
    }

    /// A radio-browser station is live whatever it streams, and keeps its own name.
    #[test]
    fn an_mp3_station_is_live() {
        let track = super::super::YouTubeDl::live("99.8 Radio", "https://stream.zeno.fm/x");

        assert!(track.is_live());
        assert_eq!(track.title(), Some("99.8 Radio"));
    }

    /// yt-dlp's headers go over as one `-headers` argument, CRLF separated.
    #[test]
    fn ffmpeg_args_with_headers() {
        let headers = vec![
            ("User-Agent".to_string(), "Mozilla/5.0".to_string()),
            (
                "Referer".to_string(),
                "https://www.youtube.com/".to_string(),
            ),
        ];

        let args = ffmpeg_args(VOV3, &headers);

        let at = args
            .iter()
            .position(|arg| arg == "-headers")
            .expect("the headers are passed to ffmpeg");
        assert_eq!(
            args[at + 1],
            "User-Agent: Mozilla/5.0\r\nReferer: https://www.youtube.com/"
        );
    }

    /// A filter chain on a live source rides in front of the PCM output, and nothing else
    /// about the command line changes.
    #[test]
    fn a_live_chain_sits_in_front_of_the_output() {
        assert_eq!(
            live_args_with_chain(VOV3, &[], "bass=g=4"),
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
                "-i",
                VOV3,
                "-vn",
                "-af",
                "bass=g=4",
                "-f",
                "s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "pipe:1",
            ]
        );
    }

    /// The bytes arrive on stdin, and `-ss` sits behind `-i`: a pipe cannot be seeked, so
    /// ffmpeg decodes past the position. The output is the same PCM the live path ends with.
    #[test]
    fn a_piped_track_reads_stdin_and_seek_behind_it() {
        assert_eq!(
            piped_args("bass=g=12", 30.0),
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-ss",
                "30.000",
                "-i",
                "pipe:0",
                "-af",
                "bass=g=12",
                "-vn",
                "-f",
                "s16le",
                "-ar",
                "48000",
                "-ac",
                "2",
                "pipe:1",
            ]
        );
    }

    /// The container songbird probes for, with the rate and the channel count behind it.
    #[test]
    fn the_container_header_comes_first() {
        let mut source = PcmSource::over(Box::new(std::io::empty()));

        let mut header = [0u8; 16];
        source
            .read_exact(&mut header)
            .expect("the header is readable");

        assert_eq!(&header[..8], b"SbirdRaw");
        assert_eq!(
            u32::from_le_bytes(header[8..12].try_into().unwrap()),
            48_000
        );
        assert_eq!(u32::from_le_bytes(header[12..16].try_into().unwrap()), 2);
    }

    /// A short-lived process, so the kill of a stream has something to reap: `sleep` on
    /// Unix, `ping` on Windows, both outliving the drop that follows.
    fn lingering_child() -> std::process::Child {
        let mut command = if cfg!(windows) {
            std::process::Command::new("cmd")
        } else {
            std::process::Command::new("sleep")
        };

        if cfg!(windows) {
            command.args(["/C", "ping -n 4 127.0.0.1 > nul"]);
        } else {
            command.arg("4");
        }

        command
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("a short-lived process starts")
    }

    /// Whether the process is still in the process table as a zombie: killed and not waited
    /// for, it is; reaped, its entry is gone.
    #[cfg(unix)]
    fn is_zombie(pid: u32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            // No entry at all: the process was reaped.
            return false;
        };

        stat.rsplit(')')
            .next()
            .is_some_and(|after| after.trim_start().starts_with('Z'))
    }

    /// Dropping the stream takes its ffmpeg with it and reaps it: a killed child that is
    /// never waited for stays a zombie, holding its pipes and its slot in the process table
    /// until the whole bot exits.
    #[test]
    fn dropping_the_stream_reaps_the_process_behind_it() {
        let child = lingering_child();
        let pid = child.id();

        drop(PcmSource::new(child));

        #[cfg(unix)]
        assert!(
            !is_zombie(pid),
            "the process {pid} is left behind as a zombie"
        );
        #[cfg(not(unix))]
        let _ = pid;
    }

    /// s16 samples are widened to f32, and a read that stops inside a frame keeps its
    /// byte for the next read.
    #[test]
    fn s16_samples_become_f32_across_read_boundaries() {
        // Two whole samples, split so that no read ever carries a full frame.
        let mut source = PcmSource::over(Box::new(OneByteReader(std::io::Cursor::new(vec![
            0x00, 0x40, // 16384: half scale
            0xFF, 0x7F, // 32767: nearly full scale
        ]))));

        let mut all = [0u8; 16 + 8];
        source
            .read_exact(&mut all)
            .expect("both samples come through");

        let samples: Vec<f32> = all[16..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pair| f32::from_le_bytes(*pair))
            .collect();

        assert_eq!(samples.len(), 2);
        assert!(
            (samples[0] - 0.5).abs() < 1e-6,
            "16384 is half scale, got {}",
            samples[0]
        );
        assert!(
            (samples[1] - 32767.0 / 32768.0).abs() < 1e-6,
            "the split frame was reassembled, got {}",
            samples[1]
        );
    }

    /// The source is read 5 s ahead of what is played and no further, and every byte comes
    /// out in order.
    #[test]
    fn a_live_source_is_read_ahead_of_playback() {
        use super::{BUFFER_CHUNK, BUFFER_CHUNKS, ReadAhead};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        struct Counted(std::io::Cursor<Vec<u8>>, Arc<AtomicUsize>);
        impl Read for Counted {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let read = self.0.read(buf)?;
                self.1.fetch_add(read, Ordering::SeqCst);
                Ok(read)
            }
        }

        let data: Vec<u8> = (0..BUFFER_CHUNK * BUFFER_CHUNKS * 2 + 7)
            .map(|at| (at % 251) as u8)
            .collect();
        let taken = Arc::new(AtomicUsize::new(0));
        let mut ahead = ReadAhead::new(Box::new(Counted(
            std::io::Cursor::new(data.clone()),
            taken.clone(),
        )));

        let mut played = vec![0u8; 1];
        ahead.read_exact(&mut played).expect("the first byte plays");

        let full = BUFFER_CHUNK * BUFFER_CHUNKS;
        let until = Instant::now() + Duration::from_secs(5);
        while taken.load(Ordering::SeqCst) < full && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(50));

        let read = taken.load(Ordering::SeqCst);
        assert!(read >= full, "only {read} bytes were read ahead");
        assert!(read < data.len(), "the buffer is bounded");

        ahead.read_to_end(&mut played).expect("the rest plays");
        assert!(played == data, "the bytes come out as they went in");
    }

    /// The real stream, decoded: ten seconds of VOV3 must carry at least five seconds of
    /// audio that is not silence.
    #[tokio::test]
    #[ignore = "needs ffmpeg on PATH and the network"]
    async fn vov3_delivers_non_silent_audio() -> Result<(), std::io::Error> {
        let meta = meta(json!({"url": VOV3, "protocol": "m3u8", "duration": null}));
        assert!(is_live(&meta));

        let input = play_live(&meta).await.expect("ffmpeg must start");
        let seconds = tokio::task::spawn_blocking(move || non_silent_seconds(input, 10))
            .await
            .expect("the reader did not panic")?;

        println!("{seconds:.1} s of the 10 s was not silence");

        assert!(
            seconds >= 5.0,
            "only {seconds:.1} s of the 10 s was not silence"
        );

        Ok(())
    }

    /// A real song played with bass boost on it: ten seconds of a YouTube track through
    /// the filter chain must carry audio that is not silence.
    ///
    /// This is the whole path a `/filter` turn-on takes: the track is downloaded as usual,
    /// its tail file is piped into ffmpeg's stdin, and what comes back out is what is
    /// played.
    #[tokio::test]
    #[ignore = "downloads a real track; needs ffmpeg on PATH and the network"]
    async fn bass_boost_plays_a_real_song() -> Result<(), std::io::Error> {
        let config = std::sync::Arc::new(YtdlpConfig::default());
        let uv_dir = std::env::temp_dir().join("turto-uv-e2e");

        setup_bun(&config, "bun").await.expect("setup_bun");
        setup_uv(&config, &uv_dir).await.expect("setup_uv");
        sidecar::init(&config).await.expect("sidecar init");

        let mut filters = Filters::default();
        filters.turn_on(Effect::BassBoost(3));

        let ytdl = YouTubeDl::new(SONG);
        let (meta, input) = ytdl
            .play_with(&filters, None)
            .await
            .expect("a filtered track must start");

        assert!(!is_live(&meta), "a video is not a live stream");
        assert_eq!(
            ffmpeg_chain(&filters).as_deref(),
            Some("bass=g=12"),
            "the chain the test asked for"
        );

        let seconds = tokio::task::spawn_blocking(move || non_silent_seconds(input, 10))
            .await
            .expect("the reader did not panic")?;

        println!("{seconds:.1} s of the 10 s was not silence");

        assert!(
            seconds >= 5.0,
            "only {seconds:.1} s of the 10 s was not silence"
        );

        // The yt-dlp sidecar is a process of its own: leaving it running keeps the run
        // going long after the test itself is done.
        sidecar::shutdown().await;

        Ok(())
    }

    /// Dropping the input takes ffmpeg with it: no orphan process left behind by a
    /// skipped live track.
    #[tokio::test]
    #[ignore = "needs ffmpeg on PATH"]
    async fn dropping_the_input_kills_ffmpeg() -> Result<(), std::io::Error> {
        let killed = tokio::task::spawn_blocking(|| -> Result<bool, std::io::Error> {
            // An endless source: the process would still be running if nothing killed it.
            let args = endless_args();

            let child = Command::new("ffmpeg")
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .map_err(std::io::Error::other)?;
            let pid = child.id();

            {
                let input = Input::Live(
                    LiveInput::Raw(AudioStream {
                        input: Box::new(PcmSource::new(child)),
                    }),
                    None,
                );
                let Input::Live(LiveInput::Raw(stream), _) = input else {
                    panic!("a live source must come back as a raw stream");
                };
                let mut source = stream.input;
                let mut buf = [0u8; 4096];

                for _ in 0..10 {
                    if source.read(&mut buf)? == 0 {
                        break;
                    }
                }
                // `input` ends here, so the stream is dropped.
            }

            for _ in 0..30 {
                if !pid_alive(pid) {
                    return Ok(true);
                }
                std::thread::sleep(Duration::from_millis(100));
            }

            Ok(false)
        })
        .await
        .expect("the reader did not panic")?;

        assert!(killed, "ffmpeg survived the stream being dropped");

        Ok(())
    }

    /// Is the process still there? A pid that answers is a process still running.
    #[cfg(windows)]
    fn pid_alive(pid: u32) -> bool {
        Command::new("tasklist")
            .args(["/fi", &format!("PID eq {pid}")])
            .output()
            .is_ok_and(|out| !String::from_utf8_lossy(&out.stdout).contains("No tasks"))
    }

    #[cfg(unix)]
    fn pid_alive(pid: u32) -> bool {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// The same output ffmpeg is asked for, over a generated tone instead of a stream:
    /// endless, so a process nothing kills would still be running.
    fn endless_args() -> Vec<String> {
        [
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440",
            "-vn",
            "-f",
            "s16le",
            "-ar",
            "48000",
            "-ac",
            "2",
            "pipe:1",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect()
    }

    /// A reader that hands over one byte at a time, so frames land across reads.
    struct OneByteReader(std::io::Cursor<Vec<u8>>);

    impl Read for OneByteReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(&mut buf[..1])
        }
    }

    /// Read `secs` seconds of the stream and report how much of it was not silence.
    ///
    /// The audio arrives in real time, so the read is bounded by the clock and not by the
    /// end of the source -- a live source never ends.
    fn non_silent_seconds(input: Input, secs: u64) -> Result<f64, std::io::Error> {
        let Input::Live(LiveInput::Raw(stream), _) = input else {
            panic!("a live source must come back as a raw stream");
        };
        let mut source = stream.input;

        let mut header = [0u8; 16];
        source.read_exact(&mut header)?;
        assert_eq!(&header[..8], b"SbirdRaw", "songbird's raw container");
        assert_eq!(
            u32::from_le_bytes(header[8..12].try_into().unwrap()),
            48_000
        );
        assert_eq!(u32::from_le_bytes(header[12..16].try_into().unwrap()), 2);

        let frame = std::mem::size_of::<f32>() * 2;
        let mut chunk = vec![0u8; frame * 48_000 / 50];
        let mut loud = 0u64;
        let until = Instant::now() + Duration::from_secs(secs);

        while Instant::now() < until {
            let read = source.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            for pair in chunk[..read - read % frame].chunks_exact(frame) {
                let left = f32::from_le_bytes(pair[..4].try_into().unwrap());
                let right = f32::from_le_bytes(pair[4..].try_into().unwrap());
                if left.abs().max(right.abs()) > SILENCE {
                    loud += 1;
                }
            }
        }

        Ok(loud as f64 / 48_000.0)
    }
}
