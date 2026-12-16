//! The tunnel over a Tokio stream: the handshake, then a task that carries
//! records between the relay stream and a plain in-memory pipe, whose
//! other end the caller reads and writes like any socket (hyper serves the
//! daemon's API over it unchanged).

use crate::{
    Error, Initiator, Responder, Result, Transport,
    frame::{self, Decoder},
    handshake::ANSWER_LEN,
    record::{MAX_DATA, MAX_RECORD, Opened},
};
use std::{
    io,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, duplex},
    task::JoinHandle,
};

/// How much plaintext the pipe holds each way before the pump waits.
const PIPE: usize = 64 * 1024;

/// A full drop (not a write half-close) bounds even a blocked stream flush.
const DRAIN: Duration = Duration::from_secs(3);

/// Plaintext with authenticated EOF. Shutdown finishes only the write side.
#[derive(Debug)]
pub struct TunnelIo {
    pipe: DuplexStream,
    peer_closed: Arc<AtomicBool>,
    _lifetime: oneshot::Sender<()>,
}

impl AsyncRead for TunnelIo {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.remaining();
        std::task::ready!(Pin::new(&mut self.pipe).poll_read(cx, buf))?;
        if before != 0 && before == buf.remaining() && !self.peer_closed.load(Ordering::Acquire) {
            return Poll::Ready(Err(io::ErrorKind::UnexpectedEof.into()));
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for TunnelIo {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.pipe).poll_write(cx, data)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}

/// A finished tunnel: the plaintext end, and the task carrying it.
#[derive(Debug)]
pub struct Tunnel {
    /// Transcript hash for application proofs.
    pub hash: [u8; 32],
    /// Dropping this end gives the pump three seconds to drain and close.
    pub io: TunnelIo,
    /// The dialer's static X25519 key (the listener's, on the dialer's
    /// side, is the one it pinned).
    pub remote: [u8; 32],
    /// Succeeds after both close records cross and the local one is flushed.
    pub task: JoinHandle<Result<()>>,
}

impl Tunnel {
    /// Finish queued writes and wait for a two-way close within the drop grace period.
    pub async fn close(self) -> Result<()> {
        drop(self.io);
        self.task.await.map_err(|_| Error::Closed)?
    }
}

/// Dials over `stream`: sends `first` (from [`Initiator::session`] or
/// [`Initiator::pairing`]) and finishes on the listener's answer.
pub async fn connect<S>(
    mut stream: S,
    initiator: Initiator,
    first: &[u8],
    listener: [u8; 32],
) -> Result<Tunnel>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    write_frame(&mut stream, first).await?;
    let answer = read_frame(&mut stream, ANSWER_LEN..=ANSWER_LEN).await?;
    let (transport, hash) = initiator.finish(&answer)?;
    Ok(start(stream, Vec::new(), transport, hash, listener))
}

/// Listens over `stream`: reads the dialer's first message, asks
/// `authorize` whether its static key may connect, and answers only then.
/// A refused dialer hears nothing. The first message is replayable, so
/// `authorize` must only check permission, never mark the peer seen.
/// Returns only after reading authenticated application bytes, preserved
/// for the caller. The dialer must speak first; apply a deadline to this call.
pub async fn accept<S>(
    mut stream: S,
    responder: Responder<'_>,
    authorize: impl FnOnce(&[u8; 32]) -> bool,
) -> Result<Tunnel>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let len = responder.first_len();
    let first = read_frame(&mut stream, len..=len).await?;
    let pending = responder.read(&first)?;
    let remote = pending.remote();
    if !authorize(&remote) {
        return Err(Error::Refused);
    }
    let (answer, mut transport, hash) = pending.accept()?;
    write_frame(&mut stream, &answer).await?;
    // No pump or application side effects until the dialer confirms the keys.
    loop {
        let record = read_frame(&mut stream, 1..=MAX_RECORD).await?;
        match transport.open(&record)? {
            Opened::Data(data) if data.is_empty() => continue,
            Opened::Data(data) => return Ok(start(stream, data, transport, hash, remote)),
            Opened::Closed => return Err(Error::Closed),
        }
    }
}

fn start<S>(
    stream: S,
    initial: Vec<u8>,
    transport: Transport,
    hash: [u8; 32],
    remote: [u8; 32],
) -> Tunnel
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (pipe, inner) = duplex(PIPE);
    let (lifetime, dropped) = oneshot::channel();
    let peer_closed = Arc::new(AtomicBool::new(false));
    let io = TunnelIo {
        pipe,
        peer_closed: peer_closed.clone(),
        _lifetime: lifetime,
    };
    let task = tokio::spawn(async move {
        let run = pump(stream, initial, transport, inner, peer_closed);
        tokio::pin!(run);
        tokio::select! {
            result = &mut run => result,
            _ = dropped => tokio::time::timeout(DRAIN, run).await.map_err(|_| Error::Closed)?,
        }
    });
    Tunnel {
        hash,
        io,
        remote,
        task,
    }
}

async fn write_frame<S: AsyncWrite + Unpin>(stream: &mut S, message: &[u8]) -> Result<()> {
    let framed = frame::encode(message)?;
    stream.write_all(&framed).await.map_err(|_| Error::Closed)?;
    stream.flush().await.map_err(|_| Error::Closed)
}

/// Reads one frame, never more than the frame needs.
async fn read_frame<S: AsyncRead + Unpin>(
    stream: &mut S,
    lengths: std::ops::RangeInclusive<usize>,
) -> Result<Vec<u8>> {
    let len = usize::from(stream.read_u16().await.map_err(|_| Error::Closed)?);
    if !lengths.contains(&len) {
        return Err(Error::Malformed);
    }
    let mut frame = vec![0; len];
    stream
        .read_exact(&mut frame)
        .await
        .map_err(|_| Error::Closed)?;
    Ok(frame)
}

/// Bytes on their way out of the pump, kept until the other side takes
/// them: a write that waits never stops the pump reading the other way.
#[derive(Default)]
struct Pending {
    bytes: Vec<u8>,
    sent: usize,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.sent == self.bytes.len()
    }

    fn rest(&self) -> &[u8] {
        &self.bytes[self.sent..]
    }

    fn set(&mut self, bytes: Vec<u8>) {
        self.bytes = bytes;
        self.sent = 0;
    }

    /// Counts `written` bytes as taken; none taken means the other side
    /// is gone.
    fn advance(&mut self, written: usize) -> Result<()> {
        if written == 0 {
            return Err(Error::Closed);
        }
        self.sent += written;
        Ok(())
    }
}

/// Carries records until both sides close: plaintext from the pipe is
/// sealed and framed onto the stream; frames from the stream are opened
/// into the pipe.
///
/// Each direction holds at most one record and moves on its own. Were a
/// write awaited to its end, two peers sending at once would each fill
/// the stream and wait for the other to read, which neither then does.
async fn pump<S>(
    stream: S,
    initial: Vec<u8>,
    mut transport: Transport,
    pipe: DuplexStream,
    peer_closed: Arc<AtomicBool>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut from_peer, mut to_peer) = tokio::io::split(stream);
    let (mut from_local, mut to_local) = tokio::io::split(pipe);
    let mut plain = vec![0; MAX_DATA];
    let mut chunk = vec![0; MAX_RECORD];
    let mut decoder = Decoder::default();
    let mut inbound = Pending {
        bytes: initial,
        sent: 0,
    };
    let mut outbound = Pending::default();
    let mut local_open = true;
    let mut peer_open = true;
    let mut reading = true;
    let mut unflushed = false;
    loop {
        // Frames already buffered go first, so a burst is not left behind.
        // One at a time: the peer's close is seen only after its data left.
        if !peer_open && !local_open && outbound.is_empty() && !unflushed {
            return Ok(());
        }
        if peer_open
            && inbound.is_empty()
            && let Some(frame) = decoder.next_frame()
        {
            match transport.open(&frame)? {
                Opened::Data(data) if reading => inbound.set(data),
                Opened::Data(_) => (),
                Opened::Closed => {
                    peer_open = false;
                    peer_closed.store(true, Ordering::Release);
                    let _ = to_local.shutdown().await;
                }
            }
            continue;
        }
        let wanted = decoder.wanted().clamp(4_096, MAX_RECORD);
        let flushing = unflushed && outbound.is_empty();
        tokio::select! {
            read = from_peer.read(&mut chunk[..wanted]), if peer_open && inbound.is_empty() => {
                let read = read.map_err(|_| Error::Closed)?;
                if read == 0 {
                    // Cut without a close record: the relay or network.
                    return Err(Error::Closed);
                }
                decoder.push(&chunk[..read])?;
            }
            written = to_local.write(inbound.rest()), if !inbound.is_empty() => {
                // The reader can be gone while a reply is still in the pipe.
                match written {
                    Ok(0) | Err(_) => {
                        reading = false;
                        inbound = Pending::default();
                    }
                    Ok(n) => inbound.advance(n)?,
                }
            }
            read = from_local.read(&mut plain), if local_open && outbound.is_empty() => {
                let read = read.map_err(|_| Error::Closed)?;
                let record = if read == 0 {
                    local_open = false;
                    transport.seal_close()?
                } else {
                    transport.seal(&plain[..read], Instant::now())?
                };
                outbound.set(frame::encode(&record)?);
            }
            // One branch for the stream's write half: the record, then
            // its flush.
            written = async {
                if flushing {
                    to_peer.flush().await.map(|()| 0)
                } else {
                    to_peer.write(outbound.rest()).await
                }
            }, if flushing || !outbound.is_empty() => {
                let written = written.map_err(|_| Error::Closed)?;
                if flushing {
                    unflushed = false;
                } else {
                    outbound.advance(written)?;
                    unflushed = outbound.is_empty();
                }
            }
        }
    }
}
