//! The end-to-end tunnel inside a relay stream (`docs/relay-plan.md`,
//! End-to-end encryption). A relay joins two byte streams and sees every
//! byte; this is what keeps it from reading, changing, or posing as either
//! side.
//!
//! - **Handshake** ([`handshake`]): `Noise_IKpsk2_25519_ChaChaPoly_SHA256`,
//!   hybrid with ML-KEM-768. The dialer knows the listener's static keys
//!   from pairing; it encapsulates to the listener's ML-KEM key inside the
//!   first message, and the shared secret is the Noise PSK, mixed in at
//!   the end of the second. Session traffic confidentiality and listener
//!   authentication are hybrid (X25519 or ML-KEM-768 suffices). Dialer
//!   authentication is X25519 only; a listener must receive authenticated
//!   data to confirm liveness. Pairing uses the same pattern with a PSK derived
//!   from the QR's secret instead.
//! - **Records** ([`record`]): ChaCha20-Poly1305 with Noise's 64-bit
//!   counters and 256-byte buckets. Each sender flags a rekey on its
//!   2^20th data record or when a send observes ten minutes elapsed.
//! - **Framing** ([`frame`]): each handshake message and record is a
//!   big-endian `u16` length and that many bytes.
//! - **Sealed boxes** ([`sealed`]): one message under a random 32-byte
//!   secret, for a relay to hold bytes it cannot read or change.
//!
//! The core is sans-I/O, so the iOS app's Swift copy follows it step for
//! step and is checked against the vectors `tests/vectors.rs` writes.
//! With the `tokio` feature, `stream` runs it over any Tokio stream.
//!
//! Static keys and owned handshake secrets are wiped on drop. This is not
//! complete memory erasure: snow 0.10 retains its own copies of keys and
//! PSKs without zeroizing them. Callers must protect any exported copies.

mod error;
pub mod frame;
pub mod handshake;
pub mod keys;
pub mod record;
pub mod sealed;
#[cfg(feature = "tokio")]
pub mod stream;

pub use error::{Error, Result};
pub use handshake::{Initiator, Pending, Responder};
pub use keys::{Identity, Keys};
pub use record::Transport;

/// The Noise protocol every handshake runs.
pub const PROTOCOL: &str = "Noise_IKpsk2_25519_ChaChaPoly_SHA256";
/// This tunnel's version, bound into every handshake's prologue.
pub const VERSION: u8 = 1;
/// The largest Noise message: a frame's length is a `u16`.
pub const MAX_MESSAGE: usize = 65_535;

#[cfg(test)]
mod tests;
