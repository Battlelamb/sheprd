//! The handshake: `Noise_IKpsk2_25519_ChaChaPoly_SHA256`, two messages.
//!
//! ```text
//! <- s
//! ...
//! -> e, es, s, ss        payload: version ‖ ML-KEM ciphertext (sessions)
//! <- e, ee, se, psk      payload: version
//! ```
//!
//! **Sessions.** The dialer knows the listener's [`Identity`] from pairing.
//! It encapsulates to the listener's ML-KEM-768 key and sends the
//! ciphertext in the first message, already encrypted under `es` and `ss`;
//! the shared secret is the PSK, mixed in at the end of the second
//! message. Session traffic confidentiality and listener authentication
//! are hybrid. Dialer authentication uses X25519 alone: the dialer's
//! ML-KEM key is unused, and its identity in message one is classical.
//!
//! **Pairing.** The dialer knows only the listener's X25519 key and
//! identity fingerprint, from the QR. The PSK comes from the QR's secret,
//! so only someone who saw the QR completes it, and a recording stays
//! closed even to a quantum computer. The listener's full identity, and
//! the dialer's, cross inside the tunnel afterwards.
//!
//! The prologue binds the version, the mode, the relay route, and the
//! listener's identity fingerprint, so a stream cannot be replayed onto
//! another route or listener. The listener learns the dialer's static key
//! from the first message and decides, before answering, whether it is
//! one it accepts ([`Pending`]). The first message is replayable on that
//! route. Only an authenticated inbound record confirms a live dialer.
//! Version is bound before decryption: the payload byte checks consistency,
//! not negotiation; version and key mismatches can both fail authentication.

use crate::{
    Error, PROTOCOL, Result, VERSION,
    keys::{Identity, Keys, MLKEM_CIPHERTEXT_LEN, X25519_LEN, validate_x25519},
    record::Transport,
};
use hkdf::Hkdf;
use sha2::Sha256;
use snow::{Builder, HandshakeState};
use zeroize::Zeroizing;

// IK: e, encrypted static, encrypted version and optional KEM ciphertext.
const PAIRING_LEN: usize = 32 + 48 + 17;
const SESSION_LEN: usize = PAIRING_LEN + MLKEM_CIPHERTEXT_LEN;
pub(crate) const ANSWER_LEN: usize = 32 + 17;

/// What every prologue starts with.
const PROLOGUE: &[u8] = b"sheprd-tunnel/v1\0";
/// Where the PSK goes: `psk2`, at the end of the second message.
const PSK_AT: u8 = 2;
/// The salt that turns a pairing secret into the handshake's PSK.
const PAIRING_SALT: &[u8] = b"sheprd-tunnel/pairing/v1";
/// Domain separator for the optional transcript code.
const CODE_SALT: &[u8] = b"sheprd-tunnel/pairing-code/v1";
/// A relay route's length: the SHA-256 of the listener's relay key.
pub const ROUTE_LEN: usize = 32;
/// A pairing secret's length, as the QR carries it.
pub const SECRET_LEN: usize = 32;

/// Which handshake: a paired device's session, or pairing a new one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Session,
    Pairing,
}

impl Mode {
    const fn byte(self) -> u8 {
        match self {
            Self::Session => 1,
            Self::Pairing => 2,
        }
    }
}

/// The prologue both sides bind: version, mode, route, and the listener.
#[must_use]
pub fn prologue(mode: Mode, route: &[u8; ROUTE_LEN], listener: &[u8; 32]) -> Vec<u8> {
    [PROLOGUE, &[VERSION, mode.byte()], route, listener].concat()
}

/// The pairing handshake's PSK, from the QR's secret.
#[must_use]
pub fn pairing_psk(secret: &[u8; SECRET_LEN]) -> Zeroizing<[u8; 32]> {
    let mut psk = Zeroizing::new([0; 32]);
    // A 32-byte output is always within HKDF-SHA256's limit.
    let _ = Hkdf::<Sha256>::new(Some(PAIRING_SALT), secret).expand(b"psk", &mut *psk);
    psk
}

/// Optional six-digit transcript comparison for the shared vectors.
/// Desktop claims display the daemon's code instead.
#[must_use]
pub fn pairing_code(handshake_hash: &[u8]) -> u32 {
    let mut bytes = [0; 4];
    let _ = Hkdf::<Sha256>::new(Some(CODE_SALT), handshake_hash).expand(b"code", &mut bytes);
    u32::from_be_bytes(bytes) % 1_000_000
}

/// What a test fixes that a real handshake draws at random.
#[derive(Default)]
pub(crate) struct Fixed {
    #[cfg(test)]
    pub(crate) ephemeral: Option<[u8; 32]>,
    #[cfg(test)]
    pub(crate) encapsulation: Option<[u8; 32]>,
}

fn builder<'a>(
    local: &'a [u8; X25519_LEN],
    prologue: &'a [u8],
    _fixed: &'a Fixed,
) -> Result<Builder<'a>> {
    let params = PROTOCOL.parse().map_err(Error::Handshake)?;
    let builder = Builder::new(params)
        .local_private_key(local)
        .map_err(Error::Handshake)?
        .prologue(prologue)
        .map_err(Error::Handshake)?;
    #[cfg(test)]
    if let Some(ephemeral) = &_fixed.ephemeral {
        return Ok(builder.fixed_ephemeral_key_for_testing_only(ephemeral));
    }
    Ok(builder)
}

/// The dialer's side, after its first message.
#[derive(Debug)]
pub struct Initiator {
    state: HandshakeState,
}

impl Initiator {
    /// Dials a paired listener: its pinned `listener` identity, on `route`.
    /// Returns the first message to send.
    pub fn session(
        local: &Keys,
        listener: &Identity,
        route: &[u8; ROUTE_LEN],
    ) -> Result<(Self, Vec<u8>)> {
        Self::session_fixed(local, listener, route, &Fixed::default())
    }

    pub(crate) fn session_fixed(
        local: &Keys,
        listener: &Identity,
        route: &[u8; ROUTE_LEN],
        fixed: &Fixed,
    ) -> Result<(Self, Vec<u8>)> {
        let mut randomness = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *randomness).map_err(Error::Random)?;
        #[cfg(test)]
        if let Some(value) = fixed.encapsulation {
            *randomness = value;
        }
        let (ciphertext, shared) = listener.encapsulate(&randomness)?;
        let prologue = prologue(Mode::Session, route, &listener.fingerprint());
        let secret = local.x25519_secret();
        let remote = listener.x25519();
        let mut state = builder(secret, &prologue, fixed)?
            .remote_public_key(&remote)
            .map_err(Error::Handshake)?
            .build_initiator()
            .map_err(Error::Handshake)?;
        // Known before the second message, which mixes it in.
        state
            .set_psk(usize::from(PSK_AT), &shared[..])
            .map_err(Error::Handshake)?;
        let payload = [&[VERSION][..], &ciphertext].concat();
        let message = write(&mut state, &payload)?;
        Ok((Self { state }, message))
    }

    /// Pairs with a listener known only by the QR: its X25519 key, its
    /// identity's fingerprint, its route, and the pairing secret.
    pub fn pairing(
        local: &Keys,
        listener_x25519: &[u8; X25519_LEN],
        listener_fingerprint: &[u8; 32],
        route: &[u8; ROUTE_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<(Self, Vec<u8>)> {
        Self::pairing_fixed(
            local,
            (listener_x25519, listener_fingerprint),
            route,
            secret,
            &Fixed::default(),
        )
    }

    pub(crate) fn pairing_fixed(
        local: &Keys,
        (listener_x25519, listener_fingerprint): (&[u8; X25519_LEN], &[u8; 32]),
        route: &[u8; ROUTE_LEN],
        secret: &[u8; SECRET_LEN],
        fixed: &Fixed,
    ) -> Result<(Self, Vec<u8>)> {
        validate_x25519(listener_x25519)?;
        let prologue = prologue(Mode::Pairing, route, listener_fingerprint);
        let psk = pairing_psk(secret);
        let local_secret = local.x25519_secret();
        let mut state = builder(local_secret, &prologue, fixed)?
            .remote_public_key(listener_x25519)
            .map_err(Error::Handshake)?
            .psk(PSK_AT, &psk)
            .map_err(Error::Handshake)?
            .build_initiator()
            .map_err(Error::Handshake)?;
        let message = write(&mut state, &[VERSION])?;
        Ok((Self { state }, message))
    }

    /// Reads the listener's answer: the tunnel, and the handshake's hash
    /// (for [`pairing_code`]).
    pub fn finish(mut self, answer: &[u8]) -> Result<(Transport, [u8; 32])> {
        let payload = read(&mut self.state, answer, ANSWER_LEN)?;
        if payload != [VERSION] {
            return Err(Error::Malformed);
        }
        transport(self.state)
    }
}

/// The listener's side, before the first message.
#[derive(Debug)]
pub struct Responder<'a> {
    local: &'a Keys,
    mode: Mode,
    state: HandshakeState,
}

impl<'a> Responder<'a> {
    /// Takes a paired device's session on `route`.
    pub fn session(local: &'a Keys, route: &[u8; ROUTE_LEN]) -> Result<Self> {
        Self::new(local, Mode::Session, route, None, &Fixed::default())
    }

    /// Takes a pairing dial on `route`, for the QR showing `secret`.
    pub fn pairing(
        local: &'a Keys,
        route: &[u8; ROUTE_LEN],
        secret: &[u8; SECRET_LEN],
    ) -> Result<Self> {
        Self::new(local, Mode::Pairing, route, Some(secret), &Fixed::default())
    }

    pub(crate) fn new(
        local: &'a Keys,
        mode: Mode,
        route: &[u8; ROUTE_LEN],
        secret: Option<&[u8; SECRET_LEN]>,
        fixed: &Fixed,
    ) -> Result<Self> {
        let prologue = prologue(mode, route, &local.identity().fingerprint());
        let local_secret = local.x25519_secret();
        let psk = secret.map(pairing_psk);
        let mut builder = builder(local_secret, &prologue, fixed)?;
        if let Some(psk) = &psk {
            builder = builder.psk(PSK_AT, psk).map_err(Error::Handshake)?;
        }
        let state = builder.build_responder().map_err(Error::Handshake)?;
        Ok(Self { local, mode, state })
    }

    pub(crate) fn first_len(&self) -> usize {
        match self.mode {
            Mode::Session => SESSION_LEN,
            Mode::Pairing => PAIRING_LEN,
        }
    }

    /// Reads the first message. Decapsulation waits until authorization.
    pub fn read(mut self, first: &[u8]) -> Result<Pending<'a>> {
        let expected = self.first_len();
        let payload = read(&mut self.state, first, expected)?;
        let (version, rest) = payload.split_first().ok_or(Error::Malformed)?;
        if *version != VERSION {
            return Err(Error::Malformed);
        }
        let kem = match self.mode {
            Mode::Session if rest.len() == MLKEM_CIPHERTEXT_LEN => {
                Some((self.local, rest.to_vec()))
            }
            Mode::Pairing if rest.is_empty() => None,
            _ => return Err(Error::Malformed),
        };
        let mut remote = [0; X25519_LEN];
        let given = self.state.get_remote_static().ok_or(Error::Malformed)?;
        if given.len() != X25519_LEN {
            return Err(Error::Malformed);
        }
        remote.copy_from_slice(given);
        validate_x25519(&remote)?;
        Ok(Pending {
            kem,
            remote,
            state: self.state,
        })
    }
}

/// A dial the listener has read but not answered: it checks [`Pending::remote`]
/// against its paired devices, then [`Pending::accept`]s, or drops it, which
/// sends nothing and so reveals nothing.
#[derive(Debug)]
pub struct Pending<'a> {
    kem: Option<(&'a Keys, Vec<u8>)>,
    remote: [u8; X25519_LEN],
    state: HandshakeState,
}

impl Pending<'_> {
    /// Static X25519 key in the first message, for an allowlist check only.
    /// This message can be replayed and proves neither liveness nor PSK knowledge.
    #[must_use]
    pub fn remote(&self) -> [u8; X25519_LEN] {
        self.remote
    }

    /// Answers with message two, an unconfirmed transport and transcript hash.
    /// Do not act on the peer's identity or complete pairing until you have
    /// opened application data from it under this transport's fresh keys.
    pub fn accept(mut self) -> Result<(Vec<u8>, Transport, [u8; 32])> {
        if let Some((local, ciphertext)) = self.kem {
            let shared = local.decapsulate(&ciphertext)?;
            self.state
                .set_psk(usize::from(PSK_AT), &shared[..])
                .map_err(Error::Handshake)?;
        }
        let message = write(&mut self.state, &[VERSION])?;
        let (transport, hash) = transport(self.state)?;
        Ok((message, transport, hash))
    }
}

fn write(state: &mut HandshakeState, payload: &[u8]) -> Result<Vec<u8>> {
    let mut message = vec![0; SESSION_LEN];
    let length = state
        .write_message(payload, &mut message)
        .map_err(Error::Handshake)?;
    message.truncate(length);
    Ok(message)
}

fn read(state: &mut HandshakeState, message: &[u8], expected: usize) -> Result<Vec<u8>> {
    if message.len() != expected {
        return Err(Error::Malformed);
    }
    // Both IK messages start with the sender's ephemeral public key.
    validate_x25519(message.first_chunk().ok_or(Error::Malformed)?)?;
    let mut payload = vec![0; expected];
    let length = state
        .read_message(message, &mut payload)
        .map_err(Error::Handshake)?;
    payload.truncate(length);
    Ok(payload)
}

fn transport(state: HandshakeState) -> Result<(Transport, [u8; 32])> {
    let mut hash = [0; 32];
    hash.copy_from_slice(state.get_handshake_hash());
    let state = state.into_transport_mode().map_err(Error::Handshake)?;
    Ok((Transport::new(state), hash))
}
