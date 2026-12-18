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
//! Only live sources need ffmpeg -- an ordinary video is fetched as bytes and decoded by
//! symphonia as before.

use super::YouTubeDlMetadata;
use songbird::input::{AudioStream, Input, LiveInput};
use std::{
    io::{Read, Seek, SeekFrom},
    process::{Child, Command, Stdio},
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
/// 48 kHz s16 PCM on stdout, which [`PcmSource`] carries into songbird. Task 15 puts its
/// filter chain on the same arguments.
pub fn ffmpeg_args(url: &str, headers: &[(String, String)]) -> Vec<String> {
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

    for arg in [
        "-i", url, "-vn", "-f", "s16le", "-ar", "48000", "-ac", "2", "pipe:1",
    ] {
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

    let args = ffmpeg_args(&meta.url, &sorted_headers(meta));
    tracing::debug!(arg_count = args.len(), "starting ffmpeg for a live source");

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
            input: Box::new(PcmSource::new(child)),
        }),
        None,
    ))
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
struct PcmSource {
    /// Kept only so the child dies with the stream.
    child: Option<Child>,
    /// ffmpeg's stdout. A test can hand over any reader instead.
    reader: Box<dyn Read + Send + Sync>,
    /// Converted bytes waiting to be read out.
    pending: std::collections::VecDeque<u8>,
    /// One s16 byte left over by a read that ended inside a frame.
    held: Option<u8>,
}

impl PcmSource {
    fn new(child: Child) -> Self {
        let mut child = child;
        let stdout = child
            .stdout
            .take()
            .expect("ffmpeg was spawned with a piped stdout");

        Self {
            child: Some(child),
            reader: Box::new(stdout),
            pending: header().to_vec().into(),
            held: None,
        }
    }

    /// The same source over an arbitrary reader, with the container header in front.
    #[cfg(test)]
    fn over(reader: Box<dyn Read + Send + Sync>) -> Self {
        Self {
            child: None,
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
    /// ffmpeg with it.
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
        }
    }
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

    use super::{PcmSource, ffmpeg_args, is_live, play_live};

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
