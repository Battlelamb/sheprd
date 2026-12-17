//! The QUIC transport, the relay's main one. A peer holds one connection,
//! which keeps working when it moves between networks, and each session is
//! one bidirectional stream on it. A listener gets each dial as a stream
//! the relay opens on the listener's own connection, so accepting costs no
//! new connection and no extra handshake. `wire` has the protocol.

mod error;
pub mod tls;
mod window;

pub use error::Error;
pub use window::{Widened, Window};

use crate::{
    broker,
    bucket::Outcome,
    hub::{Accepted, Hub, Registration, invitations::Reading},
    metrics::{Kind, Listen, Offense, Refused},
    splice::{Peer, splice},
    web_share::{INCOMING_WEB, encode_visitor},
    wire::{
        self, EXPORTER_LABEL, EXPORTER_LEN, INCOMING, MAX_MESSAGE, MAX_REQUEST, MAX_SMALL_MESSAGE,
        Message, Parse, Request, Status,
    },
};
use quinn::{Connection, Endpoint, RecvStream, SendStream, ServerConfig, TransportConfig, VarInt};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tls::Identity;
use tokio::{sync::broadcast::error::RecvError, time::timeout};

/// How long a new stream has to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long reading a static snapshot's sealed bytes (and optional card) may take.
const STATIC_READ_TIMEOUT: Duration = Duration::from_secs(15);
/// PNG file header validated on uploaded static link-preview cards.
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
pub use crate::pin::client_transport;
use crate::pin::{IDLE, MAX_STREAMS};

/// Binds the QUIC endpoint on `address` with `identity`.
pub fn bind(address: SocketAddr, identity: &Identity) -> Result<Endpoint, Error> {
    let mut transport = TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(VarInt::from_u32(MAX_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .datagram_receive_buffer_size(None)
        .max_idle_timeout(IDLE.try_into().ok())
        .stream_receive_window(VarInt::from_u32(window::SESSION))
        .receive_window(VarInt::from_u32(window::BASE))
        .send_window(u64::from(window::BASE));
    let mut config = ServerConfig::with_crypto(Arc::new(identity.server_crypto()?));
    config.transport_config(Arc::new(transport));
    Endpoint::server(config, address).map_err(|source| Error::Bind { address, source })
}

/// Accepts connections until the endpoint closes.
pub async fn run(endpoint: Endpoint, hub: Arc<Hub>) {
    while let Some(incoming) = endpoint.accept().await {
        // A banned address is refused before any work, even a retry.
        if hub.is_banned(incoming.remote_address().ip()) {
            hub.metrics.refuse(Refused::Banned);
            incoming.refuse();
            continue;
        }
        // A source address on a UDP packet can be forged. A stateless retry
        // makes the peer prove it receives at that address before anything
        // counts against it, so forged packets cannot use up another
        // address's connections. It costs one round trip, on a new
        // connection only: migration keeps an existing one.
        if !incoming.remote_address_validated() {
            if incoming.may_retry() {
                let _ = incoming.retry();
            } else {
                incoming.refuse();
            }
            continue;
        }
        let address = incoming.remote_address().ip();
        // Counted before the handshake, so a flood from a proven address
        // costs no cryptography beyond what the per-address limits allow:
        // how fast it may connect, and how many connections it may hold.
        match hub.allow_connect(address) {
            Outcome::Allowed => {}
            Outcome::Limited => {
                hub.offend(address, Offense::Limited);
                incoming.refuse();
                continue;
            }
            Outcome::Full => {
                incoming.refuse();
                continue;
            }
        }
        let Ok(permit) = hub.admit(address, Kind::Quic) else {
            incoming.refuse();
            continue;
        };
        // The connection's base windows, from the buffer budget: when that
        // is spent, the relay takes no more connections.
        let Some(base) = hub.reserve_buffer(address, window::base_cost()) else {
            hub.metrics.refuse(Refused::Total);
            incoming.refuse();
            continue;
        };
        let hub = Arc::clone(&hub);
        // Subscribed before the handshake, so a ban during it is not missed.
        let mut notices = hub.ban_notices();
        tokio::spawn(async move {
            let Ok(connection) = incoming.await else {
                return;
            };
            if hub.is_banned(address) {
                close_banned(&connection, &hub, address);
                return;
            }
            // A ban that evicts ends the whole connection, not only its
            // sessions. One earned by limits alone leaves it open, with its
            // listener and sessions; every new stream is still refused.
            let banned = async {
                loop {
                    match notices.recv().await {
                        Ok(()) | Err(RecvError::Lagged(_)) => {
                            if hub.is_evicted(address) {
                                return;
                            }
                        }
                        Err(RecvError::Closed) => std::future::pending::<()>().await,
                    }
                }
            };
            let window = Window::new(connection.clone(), address);
            tokio::select! {
                () = serve(connection.clone(), window, Arc::clone(&hub)) => {}
                () = banned => close_banned(&connection, &hub, address),
            }
            drop((permit, base));
        });
    }
}

/// Closes a banned peer's connection, saying why and for how long
/// ([`crate::ban`]).
fn close_banned(connection: &Connection, hub: &Hub, address: std::net::IpAddr) {
    let reason = hub.ban(address).map(|ban| ban.encode()).unwrap_or_default();
    connection.close(VarInt::from_u32(wire::code::BANNED), reason.as_bytes());
}

/// Serves each stream the peer opens until the connection ends.
async fn serve(connection: Connection, window: Arc<Window>, hub: Arc<Hub>) {
    while let Ok((send, recv)) = connection.accept_bi().await {
        let window = Arc::clone(&window);
        tokio::spawn(stream(
            connection.clone(),
            window,
            send,
            recv,
            Arc::clone(&hub),
        ));
    }
}

async fn stream(
    connection: Connection,
    window: Arc<Window>,
    mut send: SendStream,
    mut recv: RecvStream,
    hub: Arc<Hub>,
) {
    // Checked on every stream too, so nothing slips in between a ban and
    // its connection closing.
    let address = window.address;
    if hub.is_banned(address) {
        let _ = send.reset(VarInt::from_u32(wire::code::BANNED));
        return;
    }
    let request = match timeout(REQUEST_TIMEOUT, read_request(&mut recv)).await {
        Ok(Ok(request)) => request,
        // Bytes that are not a request: fishy.
        Ok(Err(Unread::Malformed)) => {
            hub.offend(address, Offense::Malformed);
            return reply_and_end(&mut send, Status::Malformed).await;
        }
        // The peer gave up on the stream, which a client may do.
        Ok(Err(Unread::Closed)) => return,
        // A slow network is not evidence of abuse.
        Err(_) => {
            return reply_and_end(&mut send, Status::Malformed).await;
        }
    };
    let Some(exported) = export(&connection) else {
        return reply_and_end(&mut send, Status::Refused).await;
    };
    match request {
        Request::Listen {
            key,
            signature,
            token,
        } => {
            let signed = wire::listen_signed(&exported);
            match broker::listen(&hub, address, &token, &key, &signature, &signed) {
                Ok(registration) => {
                    listen(connection, window, (send, recv), hub, registration).await;
                }
                Err(status) => reply_and_end(&mut send, status).await,
            }
        }
        Request::Dial {
            key,
            route,
            signature,
        } => {
            // The session's share of the windows, taken first: a relay
            // out of buffer budget turns dials away before any listener
            // hears of them.
            let Some(widened) = window.widen(&hub) else {
                return reply_and_end(&mut send, Status::Busy).await;
            };
            let signed = wire::dial_signed(&exported, &route);
            match broker::dial(&hub, address, route, &key, &signature, &signed).await {
                Ok((accepted, session)) => {
                    if !reply(&mut send, Status::Ok).await {
                        return;
                    }
                    let _held = (widened, accepted.permit, accepted.window);
                    splice(Peer::Stream { recv, send }, accepted.peer, session).await;
                }
                Err(status) => reply_and_end(&mut send, status).await,
            }
        }
        Request::PublishStatic {
            id,
            seconds,
            delete_hash,
            payload_len,
            card_id,
            card_len,
            token,
        } => {
            publish_static(
                (send, recv),
                hub,
                address,
                id,
                seconds,
                delete_hash,
                payload_len,
                card_id,
                card_len,
                &token,
            )
            .await;
        }
        Request::DeleteStatic {
            id,
            delete_token,
            token,
        } => {
            let status = broker::delete_static(&hub, address, &token, &id, &delete_token);
            reply_and_end(&mut send, status).await;
        }
    }
}

/// Releases a [`Reading`] reservation whenever a static upload finishes or
/// cancels.
struct ReadingGuard {
    reading: Arc<Reading>,
    bytes: usize,
}

impl Drop for ReadingGuard {
    fn drop(&mut self) {
        self.reading.release(self.bytes);
    }
}

#[allow(clippy::too_many_arguments)]
async fn publish_static(
    (mut send, mut recv): (SendStream, RecvStream),
    hub: Arc<Hub>,
    address: std::net::IpAddr,
    id: wire::InvitationId,
    seconds: u32,
    delete_hash: [u8; 32],
    payload_len: u32,
    card_id: wire::InvitationId,
    card_len: u32,
    token: &[u8],
) {
    let payload_size = match usize::try_from(payload_len) {
        Ok(size) => size,
        Err(_) => return reply_and_end(&mut send, Status::Malformed).await,
    };
    let card_size = match usize::try_from(card_len) {
        Ok(size) => size,
        Err(_) => return reply_and_end(&mut send, Status::Malformed).await,
    };
    let opt_card_id = (card_size > 0).then_some(card_id);
    let reservation = match broker::check_publish_static(
        &hub,
        address,
        token,
        id,
        seconds,
        payload_size,
        opt_card_id,
        card_size,
    ) {
        Ok(reservation) => reservation,
        Err(status) => return reply_and_end(&mut send, status).await,
    };
    let total = payload_size.saturating_add(card_size);
    let reading = Arc::clone(&hub.uploads);
    if !reading.hold(total) {
        return reply_and_end(&mut send, Status::Busy).await;
    }
    let _guard = ReadingGuard {
        reading,
        bytes: total,
    };
    // Header accepted: tell the publisher to send the sealed payload (and card).
    if !reply(&mut send, Status::Ok).await {
        return;
    }
    let read_body = async {
        let mut payload = vec![0u8; payload_size];
        recv.read_exact(&mut payload).await?;
        let card = if card_size > 0 {
            let mut png = vec![0u8; card_size];
            recv.read_exact(&mut png).await?;
            Some((card_id, png))
        } else {
            None
        };
        Ok::<_, quinn::ReadExactError>((payload, card))
    };
    let (payload, card) = match timeout(STATIC_READ_TIMEOUT, read_body).await {
        Ok(Ok(body)) => body,
        Ok(Err(_)) => return,
        Err(_) => {
            return reply_and_end(&mut send, Status::Timeout).await;
        }
    };
    if let Some((_, ref png)) = card
        && !png.starts_with(PNG_MAGIC)
    {
        hub.offend(address, Offense::Malformed);
        return reply_and_end(&mut send, Status::Malformed).await;
    }
    let stored = reservation.commit(
        payload,
        card,
        delete_hash,
        Duration::from_secs(u64::from(seconds)),
    );
    let status = if stored { Status::Ok } else { Status::TooMany };
    reply_and_end(&mut send, status).await;
}

/// The bytes this connection's proofs sign over.
fn export(connection: &Connection) -> Option<[u8; EXPORTER_LEN]> {
    let mut exported = [0; EXPORTER_LEN];
    connection
        .export_keying_material(&mut exported, EXPORTER_LABEL, b"")
        .ok()?;
    Some(exported)
}

/// Why no request could be read.
enum Unread {
    /// The stream ended or broke before a whole request.
    Closed,
    /// The bytes are not a request.
    Malformed,
}

/// Reads exactly one request, never past it: what follows belongs to the
/// session. Not cancel-safe, so it runs alone, under a timeout.
async fn read_request(recv: &mut RecvStream) -> Result<Request, Unread> {
    let mut bytes = Vec::with_capacity(MAX_REQUEST);
    loop {
        match Request::parse(&bytes).map_err(|_| Unread::Malformed)? {
            Parse::Done(request, _) => return Ok(request),
            Parse::Need(total) => {
                let have = bytes.len();
                bytes.resize(total, 0);
                recv.read_exact(&mut bytes[have..])
                    .await
                    .map_err(|_| Unread::Closed)?;
            }
        }
    }
}

/// What a listener's stream has sent so far, kept across the listen loop's
/// turns: a message cut off when a dial arrives is finished on the next
/// turn, never dropped, so the stream cannot fall out of step.
///
/// A message past [`MAX_SMALL_MESSAGE`] (a card) is read only within the
/// budget all listeners share, held from its header to its last byte.
#[derive(Debug, Default)]
pub(crate) struct Messages {
    bytes: Vec<u8>,
    budget: Option<Arc<Reading>>,
    held: usize,
    skipping: usize,
}

impl Messages {
    /// Messages read within `budget`. Without one, as in tests, a large
    /// message is refused.
    pub(crate) fn within(budget: Arc<Reading>) -> Self {
        Self {
            bytes: Vec::new(),
            budget: Some(budget),
            held: 0,
            skipping: 0,
        }
    }

    #[cfg(all(test, feature = "server"))]
    pub(crate) fn take(&mut self, chunk: &[u8]) -> Option<Vec<Message>> {
        self.decode(chunk)?
            .into_iter()
            .collect::<Result<_, _>>()
            .ok()
    }

    /// Skip exactly a refused card's declared body, across arbitrary reads.
    pub(crate) fn decode(&mut self, chunk: &[u8]) -> Option<Vec<Result<Message, Status>>> {
        let mut messages = Vec::new();
        let mut chunk = chunk;
        loop {
            if self.skipping > 0 {
                let n = self.skipping.min(chunk.len());
                self.skipping -= n;
                chunk = &chunk[n..];
                if self.skipping != 0 {
                    return Some(messages);
                }
                messages.push(Err(Status::Busy));
            }
            // Never buffer past what the message being read needs, so a
            // large message's reservation bounds what is held.
            let wanted = match Message::parse(&self.bytes).ok()? {
                Parse::Done(message, used) => {
                    self.bytes.drain(..used);
                    // Give a large message's memory back before its share
                    // of the budget: a kept buffer would sit outside it.
                    if self.bytes.capacity() > MAX_SMALL_MESSAGE {
                        self.bytes.shrink_to(MAX_SMALL_MESSAGE);
                    }
                    self.release();
                    messages.push(Ok(message));
                    continue;
                }
                Parse::Need(total) if total <= MAX_MESSAGE => total,
                Parse::Need(_) => return None,
            };
            if wanted > MAX_SMALL_MESSAGE && self.held < wanted {
                let more = wanted - self.held;
                if !self.budget.as_ref()?.hold(more) {
                    self.skipping = wanted - self.bytes.len();
                    self.bytes.clear();
                    self.release();
                    continue;
                }
                self.held = wanted;
                // Exactly what was held, never doubled by growth.
                self.bytes.reserve_exact(wanted - self.bytes.len());
            }
            if chunk.is_empty() {
                return Some(messages);
            }
            let take = (wanted - self.bytes.len()).min(chunk.len());
            self.bytes.extend_from_slice(&chunk[..take]);
            chunk = &chunk[take..];
        }
    }

    /// The bytes the buffer holds allocated, for the server's tests.
    #[cfg(all(test, feature = "server"))]
    pub(crate) fn capacity(&self) -> usize {
        self.bytes.capacity()
    }

    fn release(&mut self) {
        if let Some(budget) = &self.budget {
            budget.release(self.held);
        }
        self.held = 0;
    }
}

impl Drop for Messages {
    fn drop(&mut self) {
        self.release();
    }
}

async fn reply_and_end(send: &mut SendStream, status: Status) {
    if reply(send, status).await {
        let _ = send.finish();
    }
}

async fn reply(send: &mut SendStream, status: Status) -> bool {
    send.write_all(&[status as u8]).await.is_ok()
}

/// Holds a listener's stream: applies its messages about who may dial, and
/// opens a stream to it for each accepted dial, until the stream or the
/// connection ends or another listener takes the route.
async fn listen(
    connection: Connection,
    window: Arc<Window>,
    (mut send, mut recv): (SendStream, RecvStream),
    hub: Arc<Hub>,
    mut registration: Registration,
) {
    registration.set_shared_streams(usize::try_from(MAX_STREAMS).unwrap_or(0));
    if !reply(&mut send, Status::Ok).await {
        return;
    }
    let mut messages = Messages::within(hub.large_messages());
    loop {
        tokio::select! {
            incoming = registration.incoming.recv() => {
                let Some(incoming) = incoming else {
                    let code = match (&mut registration.removed).await {
                        Ok(crate::hub::Removal::Banned) => wire::code::BANNED,
                        Ok(crate::hub::Removal::Revoked) => wire::code::REVOKED,
                        Err(_) => { hub.metrics.listen(Listen::Replaced); wire::code::REPLACED }
                    };
                    let _ = send.reset(VarInt::from_u32(code));
                    return;
                };
                let Some(accepted) = hub.accept(incoming.session) else {
                    continue;
                };
                // Dropping the acceptance sender reports Busy.
                let Some(widened) = window.widen(&hub) else {
                    continue;
                };
                let connection = connection.clone();
                let limit = hub.limits.accept_timeout;
                tokio::spawn(async move {
                    // Bounded by the dial's own wait, and dropped as soon
                    // as the dial gives up, so a listener that grants no
                    // stream credit cannot pile up waiting tasks.
                    let open = async {
                        let (mut send, recv) = connection.open_bi().await.ok()?;
                        let header = match incoming.visitor {
                            Some(visitor) => {
                                [&[INCOMING_WEB][..], &encode_visitor(visitor)].concat()
                            }
                            None => [&[INCOMING][..], &incoming.key].concat(),
                        };
                        send.write_all(&header).await.ok()?;
                        Some((send, recv))
                    };
                    let mut accepted = accepted;
                    let opened = tokio::select! {
                        opened = timeout(limit, open) => opened.ok().flatten(),
                        () = accepted.closed() => None,
                    };
                    if let Some((send, recv)) = opened {
                        let _ = accepted.send(Accepted {
                            peer: Peer::Stream { recv, send },
                            permit: None,
                            window: Some(widened),
                        });
                    }
                });
            }
            // `read_chunk` is cancel-safe: when a dial wins the race, no
            // byte is lost, and `messages` keeps any partial message.
            chunk = recv.read_chunk(MAX_MESSAGE, true) => {
                // The stream ended or broke: stop listening.
                let Ok(Some(chunk)) = chunk else {
                    return;
                };
                // Bytes that are not messages: stop listening.
                let Some(taken) = messages.decode(&chunk.bytes) else {
                    return;
                };
                for message in taken {
                    let status = match message {
                        Ok(message) => broker::apply(&hub, &registration, message),
                        Err(status) if registration.allow_message() => status,
                        Err(_) => Status::Limited,
                    };
                    if !reply(&mut send, status).await {
                        return;
                    }
                }
            }
            _ = connection.closed() => return,
        }
    }
}
