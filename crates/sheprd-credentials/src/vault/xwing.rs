//! A vault recipient key: X-Wing's hybrid of ML-KEM-768 and X25519, so
//! sync updates waiting at rest on daemons stay closed to "record now,
//! decrypt later". The public key is the ML-KEM-768 encapsulation key then
//! the X25519 key (1,216 bytes); a ciphertext is the ML-KEM ciphertext then
//! the ephemeral X25519 key (1,120 bytes). The combiner is X-Wing's,
//! `H(ss_M || ss_X || ct_X || pk_X || label)`, with SHA-256 as `H` (the
//! workspace carries no SHA3), so it is X-Wing-shaped rather than
//! interoperable with the draft's SHA3-256 vectors.

use super::{Error, Result};
use hkdf::Hkdf;
use ml_kem::{
    B32, KeyExport as _, Seed,
    ml_kem_768::{Ciphertext, DecapsulationKey, EncapsulationKey},
};
use sha2::{Digest as _, Sha256};
use std::fmt;
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize as _, Zeroizing};

const MLKEM_PUBLIC_LEN: usize = 1_184;
const MLKEM_CIPHERTEXT_LEN: usize = 1_088;
const MLKEM_SEED_LEN: usize = 64;
const X25519_LEN: usize = 32;
/// A public key's length: ML-KEM-768 then X25519.
pub const PUBLIC_LEN: usize = MLKEM_PUBLIC_LEN + X25519_LEN;
/// A ciphertext's length: ML-KEM-768 then the ephemeral X25519 key.
pub const CIPHERTEXT_LEN: usize = MLKEM_CIPHERTEXT_LEN + X25519_LEN;
/// A secret key's encoding: the ML-KEM seed `d || z`, then X25519.
pub const SECRET_LEN: usize = MLKEM_SEED_LEN + X25519_LEN;
/// X-Wing's combiner label.
const LABEL: &[u8] = b"\\.//^\\";

/// A member's vault recipient public key, as its fleet self-record carries it.
#[derive(Clone, PartialEq, Eq)]
pub struct XWingPublicKey(Box<[u8; PUBLIC_LEN]>);

impl fmt::Debug for XWingPublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let digest = Sha256::digest(&self.0[..]);
        write!(
            f,
            "XWingPublicKey({:02x}{:02x}{:02x}{:02x}…)",
            digest[0], digest[1], digest[2], digest[3]
        )
    }
}

impl XWingPublicKey {
    /// Reads and checks a public key: the ML-KEM key passes FIPS 203's
    /// check and the X25519 key is not a low-order point.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let key: [u8; PUBLIC_LEN] = bytes.try_into().map_err(|_| Error::InvalidPublicKey)?;
        let public = Self(Box::new(key));
        public.mlkem()?;
        if !contributory(&public.x25519()) {
            return Err(Error::InvalidPublicKey);
        }
        Ok(public)
    }

    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.to_vec()
    }

    pub(super) fn x25519(&self) -> [u8; X25519_LEN] {
        let mut key = [0; X25519_LEN];
        key.copy_from_slice(&self.0[MLKEM_PUBLIC_LEN..]);
        key
    }

    fn mlkem(&self) -> Result<EncapsulationKey> {
        let key = ml_kem::kem::Key::<EncapsulationKey>::try_from(&self.0[..MLKEM_PUBLIC_LEN])
            .map_err(|_| Error::InvalidPublicKey)?;
        EncapsulationKey::new(&key).map_err(|_| Error::InvalidPublicKey)
    }

    /// A ciphertext and the shared secret in it, with fresh randomness.
    pub(super) fn encapsulate(&self) -> Result<([u8; CIPHERTEXT_LEN], Zeroizing<[u8; 32]>)> {
        let mut m = Zeroizing::new([0; 32]);
        let mut ephemeral = Zeroizing::new([0; X25519_LEN]);
        getrandom::fill(&mut *m).map_err(Error::Random)?;
        getrandom::fill(&mut *ephemeral).map_err(Error::Random)?;
        let (ct_m, ss_m) = self.mlkem()?.encapsulate_deterministic(<&B32>::from(&*m));
        let ss_m = Zeroizing::new(<[u8; 32]>::from(ss_m));
        let ephemeral = StaticSecret::from(*ephemeral);
        let ct_x = PublicKey::from(&ephemeral).to_bytes();
        let pk_x = self.x25519();
        let shared = ephemeral.diffie_hellman(&PublicKey::from(pk_x));
        if !shared.was_contributory() {
            return Err(Error::InvalidPublicKey);
        }
        let mut ciphertext = [0; CIPHERTEXT_LEN];
        ciphertext[..MLKEM_CIPHERTEXT_LEN].copy_from_slice(&ct_m);
        ciphertext[MLKEM_CIPHERTEXT_LEN..].copy_from_slice(&ct_x);
        Ok((ciphertext, combine(&ss_m, shared.as_bytes(), &ct_x, &pk_x)))
    }
}

/// A member's vault recipient secret key. Kept sealed under the member's
/// own vault key; zeroized on drop.
pub struct XWingSecretKey {
    mlkem: DecapsulationKey,
    seed: Zeroizing<[u8; MLKEM_SEED_LEN]>,
    x25519: StaticSecret,
}

impl fmt::Debug for XWingSecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("XWingSecretKey")
            .field(&self.public())
            .finish()
    }
}

impl XWingSecretKey {
    pub fn generate() -> Result<Self> {
        let mut bytes = Zeroizing::new([0; SECRET_LEN]);
        getrandom::fill(&mut *bytes).map_err(Error::Random)?;
        Self::from_bytes(&bytes[..])
    }

    /// Reads [`XWingSecretKey::to_bytes`]' encoding.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != SECRET_LEN {
            return Err(Error::Open);
        }
        let mut seed = Zeroizing::new([0; MLKEM_SEED_LEN]);
        seed.copy_from_slice(&bytes[..MLKEM_SEED_LEN]);
        let mut x25519 = [0; X25519_LEN];
        x25519.copy_from_slice(&bytes[MLKEM_SEED_LEN..]);
        let key = Self {
            mlkem: DecapsulationKey::from_seed(Seed::from(*seed)),
            seed,
            x25519: StaticSecret::from(x25519),
        };
        x25519.zeroize();
        Ok(key)
    }

    /// The secret to keep, sealed, for [`XWingSecretKey::from_bytes`].
    #[must_use]
    pub fn to_bytes(&self) -> Zeroizing<Vec<u8>> {
        let mut bytes = Zeroizing::new(Vec::with_capacity(SECRET_LEN));
        bytes.extend_from_slice(&self.seed[..]);
        bytes.extend_from_slice(self.x25519.as_bytes());
        bytes
    }

    #[must_use]
    pub fn public(&self) -> XWingPublicKey {
        let mut key = [0; PUBLIC_LEN];
        key[..MLKEM_PUBLIC_LEN].copy_from_slice(&self.mlkem.encapsulation_key().to_bytes());
        key[MLKEM_PUBLIC_LEN..].copy_from_slice(PublicKey::from(&self.x25519).as_bytes());
        XWingPublicKey(Box::new(key))
    }

    /// The shared secret in `ciphertext`. A ciphertext that is not one
    /// gives a secret no sender knows (FIPS 203's implicit rejection), so
    /// the seal it keys fails to open.
    pub(super) fn decapsulate(&self, ciphertext: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        use ml_kem::Decapsulate as _;
        if ciphertext.len() != CIPHERTEXT_LEN {
            return Err(Error::Open);
        }
        let (ct_m, ct_x) = ciphertext.split_at(MLKEM_CIPHERTEXT_LEN);
        let ct_m = Ciphertext::try_from(ct_m).map_err(|_| Error::Open)?;
        let ss_m = Zeroizing::new(<[u8; 32]>::from(self.mlkem.decapsulate(&ct_m)));
        let ct_x: [u8; X25519_LEN] = ct_x.try_into().map_err(|_| Error::Open)?;
        let shared = self.x25519.diffie_hellman(&PublicKey::from(ct_x));
        if !shared.was_contributory() {
            return Err(Error::Open);
        }
        let pk_x = PublicKey::from(&self.x25519).to_bytes();
        Ok(combine(&ss_m, shared.as_bytes(), &ct_x, &pk_x))
    }

    /// A static X25519 agreement with `peer`, which authenticates a sync
    /// update's sender to its recipients as HPKE's auth mode does.
    pub(super) fn agree(&self, peer: &XWingPublicKey) -> Result<Zeroizing<[u8; 32]>> {
        let shared = self.x25519.diffie_hellman(&PublicKey::from(peer.x25519()));
        if !shared.was_contributory() {
            return Err(Error::InvalidPublicKey);
        }
        Ok(Zeroizing::new(*shared.as_bytes()))
    }
}

fn contributory(key: &[u8; X25519_LEN]) -> bool {
    StaticSecret::from([1; X25519_LEN])
        .diffie_hellman(&PublicKey::from(*key))
        .was_contributory()
}

fn combine(
    ss_m: &[u8; 32],
    ss_x: &[u8; 32],
    ct_x: &[u8; 32],
    pk_x: &[u8; 32],
) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(
        Sha256::new()
            .chain_update(ss_m)
            .chain_update(ss_x)
            .chain_update(ct_x)
            .chain_update(pk_x)
            .chain_update(LABEL)
            .finalize()
            .into(),
    )
}

/// A 32-byte key from `ikm`, salted and bound to `info`.
pub(super) fn derive(salt: &[u8], ikm: &[u8], info: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
    let mut key = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut *key)
        .map_err(|_| Error::Seal)?;
    Ok(key)
}

/// Seals `plaintext` to one recipient key with no sender key, as the
/// pending queue does while the vault is locked: `ct || nonce || aead`.
pub(super) fn seal_to(public: &XWingPublicKey, info: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    use chacha20poly1305::{
        KeyInit as _, XChaCha20Poly1305,
        aead::{Aead as _, Payload},
    };
    let (ciphertext, shared) = public.encapsulate()?;
    let key = derive(&ciphertext, &shared[..], info)?;
    let mut nonce = [0; 24];
    getrandom::fill(&mut nonce).map_err(Error::Random)?;
    let sealed = XChaCha20Poly1305::new_from_slice(&key[..])
        .map_err(|_| Error::Seal)?
        .encrypt(
            (&nonce).into(),
            Payload {
                msg: plaintext,
                aad: info,
            },
        )
        .map_err(|_| Error::Seal)?;
    Ok([&ciphertext[..], &nonce[..], &sealed[..]].concat())
}

/// Opens what [`seal_to`] sealed to `secret`'s public key under `info`.
pub(super) fn open_from(
    secret: &XWingSecretKey,
    info: &[u8],
    sealed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    use chacha20poly1305::{
        KeyInit as _, XChaCha20Poly1305,
        aead::{Aead as _, Payload},
    };
    let (ciphertext, rest) = sealed.split_at_checked(CIPHERTEXT_LEN).ok_or(Error::Open)?;
    let (nonce, body) = rest.split_at_checked(24).ok_or(Error::Open)?;
    let nonce: &[u8; 24] = nonce.try_into().map_err(|_| Error::Open)?;
    let shared = secret.decapsulate(ciphertext)?;
    let key = derive(ciphertext, &shared[..], info)?;
    XChaCha20Poly1305::new_from_slice(&key[..])
        .map_err(|_| Error::Open)?
        .decrypt(
            nonce.into(),
            Payload {
                msg: body,
                aad: info,
            },
        )
        .map(Zeroizing::new)
        .map_err(|_| Error::Open)
}
