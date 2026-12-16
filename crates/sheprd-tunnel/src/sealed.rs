//! One message sealed under a random 32-byte secret, so a relay can hold it
//! for whoever has the secret without being able to read or change it.
//!
//! The secret yields, through HKDF-SHA-256, a 16-byte public ID the holder
//! files the box under and a ChaCha20-Poly1305 key. Each secret seals one
//! message, so a zero nonce never repeats under a key. The ID is the
//! associated data, so a box filed under another ID does not open.

use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{Error, Result};

/// The secret's length.
pub const SECRET_LEN: usize = 32;
/// The public ID's length.
pub const ID_LEN: usize = 16;
/// What sealing adds to a message: the Poly1305 tag.
pub const OVERHEAD: usize = 16;

const ID_INFO: &[u8] = b"sheprd-sealed/v1/id";
const KEY_INFO: &[u8] = b"sheprd-sealed/v1/key";

/// The public ID a box sealed under `secret` is filed under.
#[must_use]
pub fn id(secret: &[u8; SECRET_LEN]) -> [u8; ID_LEN] {
    let mut id = [0; ID_LEN];
    expand(secret, ID_INFO, &mut id);
    id
}

/// Generates a new one-time secret for every message, so the fixed nonce is safe.
pub fn seal(message: &[u8]) -> Result<(Zeroizing<[u8; SECRET_LEN]>, Vec<u8>)> {
    let mut secret = Zeroizing::new([0; SECRET_LEN]);
    getrandom::fill(&mut *secret).map_err(Error::Random)?;
    let id = id(&secret);
    let sealed = cipher(&secret)
        .encrypt(
            &Default::default(),
            Payload {
                msg: message,
                aad: &id,
            },
        )
        .map_err(|_| Error::Sealed)?;
    Ok((secret, sealed))
}

/// Opens a box sealed under `secret`.
pub fn open(secret: &[u8; SECRET_LEN], sealed: &[u8]) -> Result<Vec<u8>> {
    let id = id(secret);
    cipher(secret)
        .decrypt(
            &Default::default(),
            Payload {
                msg: sealed,
                aad: &id,
            },
        )
        .map_err(|_| Error::Sealed)
}

fn cipher(secret: &[u8; SECRET_LEN]) -> ChaCha20Poly1305 {
    let mut key = Zeroizing::new([0; 32]);
    expand(secret, KEY_INFO, &mut *key);
    ChaCha20Poly1305::new((&*key).into())
}

fn expand(secret: &[u8; SECRET_LEN], info: &[u8], out: &mut [u8]) {
    // Both outputs are far below HKDF-SHA-256's 8160-byte limit.
    let _ = Hkdf::<Sha256>::new(None, secret).expand(info, out);
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_box_opens_only_with_its_secret_and_unchanged() {
        let (secret, sealed) = seal(b"invitation").unwrap();
        let (next, _) = seal(b"invitation").unwrap();
        assert_ne!(id(&secret), id(&next));
        assert_eq!(sealed.len(), b"invitation".len() + OVERHEAD);
        assert_eq!(open(&secret, &sealed).unwrap(), b"invitation");
        assert!(matches!(open(&[7; 32], &sealed), Err(Error::Sealed)));
        let mut changed = sealed.clone();
        changed[0] ^= 1;
        assert!(matches!(open(&secret, &changed), Err(Error::Sealed)));
        assert!(matches!(open(&secret, &sealed[1..]), Err(Error::Sealed)));
    }

    #[test]
    fn ids_follow_the_secret_and_reveal_nothing_of_the_key() {
        let (one, two) = ([1; 32], [2; 32]);
        assert_eq!(id(&one), id(&one));
        assert_ne!(id(&one), id(&two));
        let mut key = [0; 32];
        expand(&one, KEY_INFO, &mut key);
        assert_ne!(id(&one), key[..ID_LEN]);
    }
}
