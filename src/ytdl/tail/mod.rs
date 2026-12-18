//! "Read while writing" scaffolding for the live tail paths: a background producer
//! drains a download into a temp file at network speed while playback tails the
//! same file at playback rate. This decouples the fetch from playback, so a slow
//! or paused consumer never holds the source connection open.
//!
//! One tail file has two ends. A [`TailWriter`] the producer fills, and a
//! [`TailHandle`] -- the shared, keep-alive end -- from which a [`TailReader`] can
//! be minted **at any point**: while the download is still running, after it has
//! completed, or again later for a replay. That is what lets one download serve both a
//! prefetch nobody is listening to yet and the playback that arrives later.
//! [`spawn_tail`] is the entry point, taking the producer for whichever byte path is in
//! play.
//!
//! Stopping the producer is *not* a reader's decision (readers come and go, and
//! songbird disposes a finished one asynchronously, possibly after its replacement
//! has attached) -- it belongs to the track's lifetime. See
//! [`Cancel`].

use super::{cancel::Cancel, chunked};
use async_trait::async_trait;
use futures::task::AtomicWaker;
use songbird::input::{AsyncAdapterStream, AsyncMediaSource, AudioStream, Input, LiveInput};
use std::{
    future::Future,
    io::{Read, SeekFrom, Write},
    pin::Pin,
    process::ChildStdin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use tempfile::NamedTempFile;
use tokio::io::{AsyncRead, AsyncSeek, AsyncWriteExt, ReadBuf};
use tracing::Instrument;

#[cfg(test)]
mod test;

/// Ring-buffer size for the async→sync bridge feeding tail downloads into
/// playback. Matches songbird's own `HttpRequest` source.
const ADAPTER_BUF: usize = 64 * 1024;

/// Start the sidecar `/download` tail: a background task drains the response into a
/// temp file at full speed while readers tail it.
pub(super) fn spawn_sidecar_tail(
    cancel: Arc<Cancel>,
    resp: reqwest::Response,
) -> std::io::Result<TailHandle> {
    spawn_tail(cancel, None, move |tail| drain_response(resp, tail))
}

/// Spawn `producer` to fill a fresh tail file, returning the handle readers are
/// minted from. `producer` returns `Ok(())` on a clean EOF or `Err` on failure --
/// surfaced to readers as a read error, never a truncated EOF, so a partial download
/// is never played.
pub(super) fn spawn_tail<P, Fut>(
    cancel: Arc<Cancel>,
    pace: Option<chunked::PaceReporter>,
    producer: P,
) -> std::io::Result<TailHandle>
where
    P: FnOnce(TailWriter) -> Fut + Send + 'static,
    Fut: Future<Output = std::io::Result<()>> + Send + 'static,
{
    let (handle, writer) = TailHandle::new(cancel.clone(), pace)?;

    // The producer holds nothing of the track but its `Cancel`, so the track is free
    // to drop mid-download -- which is what fires that cancel.
    // `in_current_span` carries the caller's `play_track` span (with the url) into the
    // detached task, so resume/chunk/finish events stay attributed.
    let finish = handle.clone();
    tokio::spawn(
        async move {
            let result = producer(writer).await;
            finish.finish(result, &cancel);
        }
        .in_current_span(),
    );

    Ok(handle)
}

/// Progress shared between a download producer and every [`TailReader`] minted
/// over the life of one tail file: the producer advances the fields, the readers
/// read them. Purely one-directional -- the reverse channel (stop fetching) is the
/// track's [`Cancel`], not part of this state.
#[derive(Debug, Default)]
struct TailState {
    /// Bytes flushed to the OS so far, so a reader never outruns durable data.
    written: AtomicU64,
    /// Set once the producer has finished, successfully or not.
    done: AtomicBool,
    /// Set before `done` on failure, so a reader that observes `done` also sees
    /// the failure and never mistakes a truncated file for a clean EOF.
    failed: AtomicBool,
    /// Wakes a reader that parked after catching up to the writer. An
    /// [`AtomicWaker`] survives across polls, avoiding the self-referential future
    /// a `Notify` would create.
    waker: AtomicWaker,
}

/// The write half of the tail file: appends bytes and publishes progress for the
/// paired [`TailReader`]s. Owns the write handle, the byte counter, and the flush
/// discipline.
pub(super) struct TailWriter {
    file: tokio::fs::File,
    state: Arc<TailState>,
    /// The track's stop signal, polled by producers between chunks.
    cancel: Arc<Cancel>,
    /// Bytes appended so far -- also the offset a recovery reopens at.
    written: u64,
}

impl TailWriter {
    fn new(file: tokio::fs::File, state: Arc<TailState>, cancel: Arc<Cancel>) -> Self {
        Self {
            file,
            state,
            cancel,
            written: 0,
        }
    }

    /// Append `bytes`, flush so the reader's separate handle sees them, then
    /// publish the new length and wake a parked reader. Flush-before-publish is the
    /// invariant that keeps the reader from outrunning durable data (tokio's `File`
    /// buffers otherwise).
    pub(super) async fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.write_all(bytes).await?;
        self.file.flush().await?;
        self.written += bytes.len() as u64;
        self.state.written.store(self.written, Ordering::Release);
        self.state.waker.wake();
        Ok(())
    }

    /// Total bytes appended so far -- what a recovery resumes from, and the only
    /// offset that is safe to resume from (anything later would leave a gap).
    pub(super) fn written(&self) -> u64 {
        self.written
    }

    /// Has the track been dropped (a skip, a removal)? Producers poll this to stop
    /// early.
    pub(super) fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// An [`AsyncMediaSource`] over a temp file being (or already) written by a
/// background download producer, whichever byte path it came from. Minted by
/// [`TailHandle::reader`], at any point in the download.
///
/// When the reader catches up to the writer:
///
/// - It parks -- returns `Poll::Pending` after registering its waker rather than
///   polling; the producer wakes it on each write and on completion.
/// - An empty region mid-download is never EOF: completion is signalled only via
///   [`TailState::done`], so playback can never be truncated.
/// - A producer failure surfaces as a read error, not a clean EOF, so songbird's
///   adapter propagates it and a truncated download is never played or cached.
pub(super) struct TailReader {
    file: std::fs::File,
    pos: u64,
    state: Arc<TailState>,
    /// The piece-wise paths' pacer: reports consumption so the fetcher stays within
    /// one window of us. `None` on the sidecar path, which cannot be paced.
    pace: Option<chunked::PaceReporter>,
}

impl AsyncRead for TailReader {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        loop {
            let written = this.state.written.load(Ordering::Acquire);
            if this.pos < written {
                let want = (written - this.pos).min(buf.remaining() as u64) as usize;
                if want == 0 {
                    return Poll::Ready(Ok(())); // caller's buffer is full
                }
                // Local temp-file read from the page cache; effectively instant.
                let dst = buf.initialize_unfilled_to(want);
                let n = this.file.read(dst)?;
                if n == 0 {
                    // The writer reported these bytes but the file is short:
                    // fail rather than signal a false EOF (silent truncation).
                    return Poll::Ready(Err(std::io::Error::other(
                        "tail download file shorter than reported progress",
                    )));
                }
                buf.advance(n);
                this.pos += n as u64;
                // Report consumption so the fetcher's pace gate stays within one
                // window of us (no-op on the sidecar path).
                if let Some(pace) = this.pace.as_ref() {
                    pace.advance(this.pos);
                }
                return Poll::Ready(Ok(()));
            }
            if this.state.done.load(Ordering::Acquire) {
                if this.state.failed.load(Ordering::Acquire) {
                    return Poll::Ready(Err(std::io::Error::other(
                        "tail download failed before completion",
                    )));
                }
                return Poll::Ready(Ok(())); // leave buf empty -> clean EOF
            }
            // Caught up to an in-progress download: park until the producer wakes
            // us. Re-check after registering so an update landing in the gap
            // between the loads above and the register is not lost.
            this.state.waker.register(cx.waker());
            if this.pos < this.state.written.load(Ordering::Acquire)
                || this.state.done.load(Ordering::Acquire)
            {
                continue;
            }
            return Poll::Pending;
        }
    }
}

impl AsyncSeek for TailReader {
    fn start_seek(self: Pin<&mut Self>, _position: SeekFrom) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "tail stream is not seekable",
        ))
    }

    fn poll_complete(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<u64>> {
        Poll::Ready(Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "tail stream is not seekable",
        )))
    }
}

#[async_trait]
impl AsyncMediaSource for TailReader {
    fn is_seekable(&self) -> bool {
        false
    }

    async fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// How much of the tail file is fed to the pipe at a time.
const PIPE_CHUNK: usize = 64 * 1024;

/// How long the pump waits before polling a caught-up reader again. The producer wakes
/// the wakers it was given, and the pump has none to give it, so the wait is what moves.
const PIPE_POLL: Duration = Duration::from_millis(20);

/// Copy a tail reader into a pipe until the download ends.
///
/// Runs on a blocking thread, so there is no reactor to wake a reader that has caught up
/// with the download: the reader is polled with a waker that does nothing, and the poll is
/// simply retried after a short wait. A clean end is the producer finishing, which the
/// reader reports as an empty read.
fn pump(
    mut reader: TailReader,
    mut out: ChildStdin,
    alive: Arc<AtomicBool>,
) -> std::io::Result<()> {
    let mut buf = [0u8; PIPE_CHUNK];
    let waker = futures::task::noop_waker_ref();
    let mut cx = Context::from_waker(waker);

    loop {
        // The process behind the pipe is gone: the track was skipped, stopped or left.
        if !alive.load(Ordering::Relaxed) {
            return Ok(());
        }

        let mut read_buf = ReadBuf::new(&mut buf);

        match Pin::new(&mut reader).poll_read(&mut cx, &mut read_buf) {
            Poll::Ready(Ok(())) => {
                let filled = read_buf.filled().len();
                if filled == 0 {
                    return Ok(());
                }

                out.write_all(read_buf.filled())?;
            }
            Poll::Ready(Err(err)) => return Err(err),
            Poll::Pending => std::thread::sleep(PIPE_POLL),
        }
    }
}

/// The shared, keep-alive end of one tail file: it owns the backing tempfile and
/// the progress state, so it can mint a [`TailReader`] whenever one is wanted and
/// settle the file's fate when the producer returns. Cloning shares both (each
/// reader gets its own OS handle, and therefore its own cursor).
///
/// The tempfile stays *linked* for as long as any handle lives, because a new
/// reader needs a fresh [`NamedTempFile::reopen`] -- something an unlinked file
/// cannot give. `try_clone()` is not an option: cloned handles share a file offset,
/// which would corrupt concurrent read/write.
#[derive(Clone, Debug)]
pub(super) struct TailHandle {
    backing: Arc<NamedTempFile>,
    state: Arc<TailState>,
    /// The fetcher's read-ahead gate, shared by every reader minted here so a late
    /// one keeps driving the same producer (`None` on the unpaced paths). Successive
    /// readers each start at 0, so `consumed` can step backwards -- which is why the
    /// reporter *stores* rather than taking a maximum: a replay must be paced against the
    /// reader actually playing, and a high-water mark would let the fetcher outrun it.
    pace: Option<chunked::PaceReporter>,
}

impl TailHandle {
    /// One fresh tail file, as a handle plus the [`TailWriter`] its producer fills.
    fn new(
        cancel: Arc<Cancel>,
        pace: Option<chunked::PaceReporter>,
    ) -> std::io::Result<(Self, TailWriter)> {
        let backing = Arc::new(NamedTempFile::new()?);
        let write_handle = tokio::fs::File::from_std(backing.reopen()?);
        let state = Arc::new(TailState::default());
        Ok((
            Self {
                backing,
                state: state.clone(),
                pace,
            },
            TailWriter::new(write_handle, state, cancel),
        ))
    }

    /// Drain a fresh reader into a pipe, on a blocking thread: ffmpeg's stdin.
    ///
    /// The reader parks while the download catches up, and a blocking thread has no
    /// reactor to wake a parked reader, so [`pump`] polls it by hand and waits between
    /// polls. The pump ends when the download does, or when ffmpeg goes away and the pipe
    /// breaks; either way nothing is left holding the file.
    pub(super) fn feed_stdin(
        &self,
        stdin: ChildStdin,
        alive: Arc<AtomicBool>,
    ) -> std::io::Result<()> {
        let reader = self.reader()?;

        tokio::task::spawn_blocking(move || match pump(reader, stdin, alive) {
            Ok(()) => tracing::debug!("the tail fed ffmpeg to its end"),
            // ffmpeg going away first is the usual end: a finished or skipped track.
            Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => {
                tracing::debug!("the tail stopped feeding ffmpeg");
            }
            Err(err) => tracing::warn!(error = %err, "the tail could not feed ffmpeg"),
        });

        Ok(())
    }

    /// Mint a reader positioned at the start of the file. Valid at any point: it
    /// serves what is durable, parks for the rest, and ends where the producer did
    /// (a clean EOF, or a read error if the producer failed).
    pub(super) fn reader(&self) -> std::io::Result<TailReader> {
        Ok(TailReader {
            file: self.backing.reopen()?,
            pos: 0,
            state: self.state.clone(),
            pace: self.pace.clone(),
        })
    }

    /// A fresh reader wrapped for songbird. `AsyncAdapterStream` spawns its own
    /// driver to pull the reader (waker-driven, no polling) into a sync
    /// `MediaSource`; the tail file is the read-ahead buffer, so the ring only has to
    /// cover a local file read.
    pub(super) fn input(&self) -> std::io::Result<Input> {
        let adapter = AsyncAdapterStream::new(Box::new(self.reader()?), ADAPTER_BUF);
        Ok(Input::Live(
            LiveInput::Wrapped(AudioStream {
                input: MediaSourceStream::new(
                    Box::new(adapter),
                    MediaSourceStreamOptions::default(),
                ),
            }),
            None,
        ))
    }

    /// Drain the whole file and discard it, resolving once the download is complete.
    /// The way to *warm* a track without playing it: it goes through a real reader, so
    /// the pacer sees consumption and lets the fetcher run to the end.
    pub(super) async fn warm(&self) -> std::io::Result<()> {
        let mut reader = self.reader()?;
        tokio::io::copy(&mut reader, &mut tokio::io::sink()).await?;
        Ok(())
    }

    /// Did this download fail? A failed tail can never serve its track, so the owner
    /// throws it away and extracts afresh rather than handing readers an error.
    pub(super) fn failed(&self) -> bool {
        self.state.failed.load(Ordering::Acquire)
    }

    /// How far the producer has got. A reader learns this by reading; only tests
    /// need to ask.
    #[cfg(test)]
    pub(super) fn written(&self) -> u64 {
        self.state.written.load(Ordering::Acquire)
    }

    /// Called once the producer finishes. A tail that did not reach the end of its track
    /// -- failed or cancelled -- is published as `failed`, so a reader gets a read error
    /// rather than a clean EOF over a partial file and the owner never reuses it as the
    /// replay cache. Publishes `failed` before `done`, and wakes parked readers last.
    fn finish(&self, result: std::io::Result<()>, cancel: &Cancel) {
        if cancel.is_cancelled() {
            // Nothing observes this today: `Cancel` is raised only by the track's `Drop`,
            // so the route back to this handle is already gone. Stored anyway so
            // "complete means whole" holds here on its own.
            self.state.failed.store(true, Ordering::Release);
            tracing::debug!("tail download cancelled");
        } else if let Err(err) = result {
            // Order matters: publish `failed` before `done` so a reader that
            // observes `done` (Acquire) is guaranteed to see `failed` too.
            self.state.failed.store(true, Ordering::Release);
            tracing::warn!(error = %err, "tail download failed");
        } else {
            tracing::info!(
                bytes = self.state.written.load(Ordering::Acquire),
                "tail download complete"
            );
        }
        self.state.done.store(true, Ordering::Release);
        self.state.waker.wake();
    }
}

/// Drain the sidecar `/download` response body into `tail` until a clean EOF or a
/// skip. A stream or tail-file write error propagates as [`std::io::Error`].
async fn drain_response(mut resp: reqwest::Response, mut tail: TailWriter) -> std::io::Result<()> {
    // Dropping the track flips `is_cancelled`, ending the loop (not a failure).
    while !tail.is_cancelled() {
        match resp.chunk().await.map_err(std::io::Error::other)? {
            Some(bytes) => tail.write(&bytes).await?,
            None => break,
        }
    }
    Ok(())
}
