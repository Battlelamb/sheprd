//! SSH key generation, OpenSSH/PEM private key inspection, and canonical
//! SHA-256 host key fingerprinting.

use crate::{Error, Result};
use russh::keys::{
    Algorithm, HashAlg, PrivateKey, PublicKey, decode_secret_key,
    ssh_key::{LineEnding, private::Ed25519Keypair},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// Canonical SHA-256 fingerprint and metadata of an SSH public/host key.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct HostKeyInfo {
    pub algorithm: String,
    pub fingerprint_sha256: String,
    pub public_key_openssh: String,
}

/// Newly generated Ed25519 SSH keypair for saving in iOS Keychain / Android Keystore.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GeneratedKeyPair {
    pub algorithm: String,
    pub private_key_openssh: String,
    pub public_key_openssh: String,
    pub fingerprint_sha256: String,
}

/// Metadata extracted from a validated private key.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InspectedKey {
    pub algorithm: String,
    pub public_key_openssh: String,
    pub fingerprint_sha256: String,
}

/// Formats an SSH public key (host key or user key) into canonical metadata.
#[must_use]
pub fn format_public_key(key: &PublicKey) -> HostKeyInfo {
    let algorithm = key.algorithm().as_str().to_owned();
    let fingerprint_sha256 = key.fingerprint(HashAlg::Sha256).to_string();
    let public_key_openssh = key.to_openssh().unwrap_or_default();
    HostKeyInfo {
        algorithm,
        fingerprint_sha256,
        public_key_openssh,
    }
}

/// Generates a fresh Ed25519 SSH keypair in OpenSSH format using OS CSPRNG.
pub fn generate_ed25519(comment: &str) -> Result<GeneratedKeyPair> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *seed)
        .map_err(|e| Error::Internal(format!("system entropy unavailable: {e}")))?;
    let keypair = Ed25519Keypair::from_seed(&seed);
    let clean_comment: String = comment
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .take(64)
        .collect();
    let comment = if clean_comment.is_empty() {
        "sheprd-mobile"
    } else {
        clean_comment.as_str()
    };
    let private_key = PrivateKey::new(keypair.into(), comment)
        .map_err(|e| Error::Internal(format!("could not build Ed25519 key: {e}")))?;
    let pem = private_key
        .to_openssh(LineEnding::LF)
        .map_err(|e| Error::Internal(format!("could not encode Ed25519 key: {e}")))?;
    let public = private_key.public_key();
    let mut pub_line = public
        .to_openssh()
        .map_err(|e| Error::Internal(format!("could not encode public key: {e}")))?;
    if !comment.is_empty() {
        pub_line.push(' ');
        pub_line.push_str(comment);
    }
    let fingerprint_sha256 = public.fingerprint(HashAlg::Sha256).to_string();
    Ok(GeneratedKeyPair {
        algorithm: Algorithm::Ed25519.as_str().to_owned(),
        private_key_openssh: pem.to_string(),
        public_key_openssh: pub_line,
        fingerprint_sha256,
    })
}

/// Decodes an OpenSSH / PEM / PKCS#8 private key (optionally encrypted).
pub fn decode_private_key(pem: &str, passphrase: Option<&str>) -> Result<PrivateKey> {
    let trimmed = pem.trim();
    if trimmed.is_empty() {
        return Err(Error::InvalidKey("private key is empty".into()));
    }
    let pass = passphrase.filter(|s| !s.is_empty());
    decode_secret_key(trimmed, pass).map_err(|err| match err {
        russh::keys::Error::KeyIsEncrypted => Error::KeyNeedsPassphrase,
        other => Error::InvalidKey(other.to_string()),
    })
}

/// Validates a private key and returns its public key and fingerprint.
pub fn inspect_private_key(pem: &str, passphrase: Option<&str>) -> Result<InspectedKey> {
    let key = decode_private_key(pem, passphrase)?;
    let info = format_public_key(key.public_key());
    Ok(InspectedKey {
        algorithm: info.algorithm,
        public_key_openssh: info.public_key_openssh,
        fingerprint_sha256: info.fingerprint_sha256,
    })
}
