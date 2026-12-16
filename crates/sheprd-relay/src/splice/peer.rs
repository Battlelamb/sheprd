//! One side of a session, over either transport: a QUIC stream, or a
//! WebSocket for networks without UDP. A session may mix them. A web
//! share's visitor is a plain TCP connection carrying its own TLS.

use crate::metrics::End;
use axum::{
    body::Bytes,
    extract::ws::{CloseFrame, Message, WebSocket},
};
use futures_util::{
    SinkExt, StreamExt,
    stream::{SplitSink, SplitStream},
};
#[cfg(feature = "quic-server")]
use quinn::{RecvStream, SendStream, VarInt};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream, ReadHalf, WriteHalf},
    net::{
        TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
};

/// The most bytes read from a pipe at once.
const PIPE_CHUNK: usize = 64 * 1024;

/// A dialer or listener, ready to be spliced.
#[derive(Debug)]
pub enum Peer {
    /// Boxed: a WebSocket is several times a stream pair's size, and only
    /// the fallback uses it.
    Socket(Box<WebSocket>),
    #[cfg(feature = "quic-server")]
    Stream { recv: RecvStream, send: SendStream },
    /// A browser reaching a web share, and the bytes the relay already
    /// read from it to find the share: they go first.
    Tcp { stream: TcpStream, read: Bytes },
    /// One end of an in-process pipe: the relay itself as a peer, as when
    /// it fetches an install link's app for a plain HTTP client.
    Pipe(DuplexStream),
}

impl Peer {
    /// The halves bytes come from and go to.
    pub(crate) fn split(self) -> (Source, Sink) {
        match self {
            Self::Socket(socket) => {
                let (sink, source) = (*socket).split();
                (Source::Socket(source), Sink::Socket(sink))
            }
            #[cfg(feature = "quic-server")]
            Self::Stream { recv, send } => (Source::Stream(recv), Sink::Stream(send)),
            Self::Tcp { stream, read } => {
                let (source, sink) = stream.into_split();
                let read = (!read.is_empty()).then_some(read);
                (Source::Tcp(source, read), Sink::Tcp(sink))
            }
            Self::Pipe(pipe) => {
                let (read, write) = tokio::io::split(pipe);
                (Source::Pipe(read), Sink::Pipe(write))
            }
        }
    }
}

/// What a source gave.
pub(crate) enum Next {
    Data(Bytes),
    /// A WebSocket ping or pong: the peer is there, though it sent no
    /// data. It is answered by the socket itself and never forwarded.
    Alive,
    /// The peer finished or went away.
    End,
    /// The peer sent something the protocol forbids: a text frame.
    Violation,
    DecodeError,
}

pub(crate) enum Source {
    Socket(SplitStream<WebSocket>),
    #[cfg(feature = "quic-server")]
    Stream(RecvStream),
    /// What is still to come, and what was read before the session.
    Tcp(OwnedReadHalf, Option<Bytes>),
    Pipe(ReadHalf<DuplexStream>),
}

impl Source {
    /// The next bytes, at most `max` of them from a stream; a WebSocket's
    /// frames are already bounded by its upgrade.
    #[cfg_attr(not(feature = "quic-server"), allow(unused_variables))]
    pub(crate) async fn next(&mut self, max: usize) -> Next {
        match self {
            Self::Socket(socket) => match socket.next().await {
                Some(Ok(Message::Binary(bytes))) => Next::Data(bytes),
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => Next::Alive,
                Some(Ok(Message::Text(_))) => Next::Violation,
                // Axum erases the decoder error (including capacity).
                // Do not assign points: it may also be a transport failure.
                Some(Err(_)) => Next::DecodeError,
                Some(Ok(Message::Close(_))) | None => Next::End,
            },
            #[cfg(feature = "quic-server")]
            Self::Stream(recv) => match recv.read_chunk(max, true).await {
                Ok(Some(chunk)) => Next::Data(chunk.bytes),
                Ok(None) | Err(_) => Next::End,
            },
            // What was read before goes first, in chunks of at most `max`,
            // as a WebSocket listener's frames must be.
            Self::Tcp(_, read @ Some(_)) => {
                let Some(mut bytes) = read.take() else {
                    return Next::End;
                };
                if bytes.len() > max.max(1) {
                    let first = bytes.split_to(max.max(1));
                    *read = Some(bytes);
                    return Next::Data(first);
                }
                Next::Data(bytes)
            }
            Self::Tcp(stream, None) => {
                let mut buffer = Vec::with_capacity(max.min(READ_CHUNK));
                match stream.read_buf(&mut buffer).await {
                    Ok(0) | Err(_) => Next::End,
                    Ok(_) => Next::Data(Bytes::from(buffer)),
                }
            }
            Self::Pipe(read) => {
                let mut bytes = vec![0; max.clamp(1, PIPE_CHUNK)];
                match read.read(&mut bytes).await {
                    Ok(0) | Err(_) => Next::End,
                    Ok(n) => {
                        bytes.truncate(n);
                        Next::Data(Bytes::from(bytes))
                    }
                }
            }
        }
    }
}

/// The most a TCP read takes at once: a TLS record and its header.
const READ_CHUNK: usize = 16 * 1024 + 256;

pub(crate) enum Sink {
    Socket(SplitSink<WebSocket, Message>),
    #[cfg(feature = "quic-server")]
    Stream(SendStream),
    Tcp(OwnedWriteHalf),
    Pipe(WriteHalf<DuplexStream>),
}

impl Sink {
    /// Sends `bytes`, or says the peer is gone.
    pub(crate) async fn send(&mut self, bytes: Bytes) -> bool {
        match self {
            Self::Socket(socket) => socket.send(Message::Binary(bytes)).await.is_ok(),
            #[cfg(feature = "quic-server")]
            Self::Stream(send) => send.write_chunk(bytes).await.is_ok(),
            Self::Tcp(stream) => stream.write_all(&bytes).await.is_ok(),
            Self::Pipe(write) => write.write_all(&bytes).await.is_ok(),
        }
    }

    /// Ends this side for `end`: a close frame on a WebSocket, a finish or
    /// reset on a stream.
    pub(crate) async fn finish(&mut self, end: End, source: Source) {
        match self {
            Self::Socket(socket) => {
                let frame = CloseFrame {
                    code: socket_code(end),
                    reason: "".into(),
                };
                // Dropping TCP with unread input can reset the peer before
                // it gets our last frames. The caller bounds this handshake.
                if socket.send(Message::Close(Some(frame))).await.is_ok()
                    && let Source::Socket(mut input) = source
                {
                    while let Some(Ok(message)) = input.next().await {
                        if matches!(message, Message::Close(_)) {
                            break;
                        }
                    }
                } else {
                    // Flush the automatic response to a peer-initiated close.
                    let _ = socket.flush().await;
                }
            }
            #[cfg(feature = "quic-server")]
            Self::Stream(send) => {
                let _ = match end {
                    End::Closed => send.finish(),
                    _ => send.reset(VarInt::from_u32(stream_code(end))),
                };
            }
            // TCP says only that it ended; the TLS inside says how.
            Self::Tcp(stream) => {
                let _ = stream.shutdown().await;
            }
            // A pipe has no codes: its reader sees the end of the bytes,
            // and knows from their count whether they all came.
            Self::Pipe(write) => {
                let _ = write.shutdown().await;
            }
        }
    }
}

fn socket_code(end: End) -> u16 {
    use super::code;
    match end {
        End::Closed => code::PEER_GONE,
        End::Expired => code::EXPIRED,
        End::Idle => code::IDLE,
        End::Protocol => code::PROTOCOL,
        End::Revoked => code::REVOKED,
        End::Banned => code::BANNED,
    }
}

#[cfg(feature = "quic-server")]
fn stream_code(end: End) -> u32 {
    match end {
        End::Closed => crate::wire::code::PEER_GONE,
        End::Expired => crate::wire::code::EXPIRED,
        End::Idle => crate::wire::code::IDLE,
        End::Protocol => crate::wire::code::PROTOCOL,
        End::Revoked => crate::wire::code::REVOKED,
        End::Banned => crate::wire::code::BANNED,
    }
}
