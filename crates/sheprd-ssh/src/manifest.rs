//! Ed25519-signed release manifest verification for Sheprd host binaries.
//!
//! Matches the exact trust model and manifest schemas of `crates/sheprd-updater`:
//! - Schema 1 (`update-manifest.json` + `update-manifest.sig`): macOS universal app tarball
//! - Schema 4 (`host-manifest.json` + `host-manifest.sig`): Linux `sheprd-remote-control`
//! - Schema 5 (`host-chat-manifest.json` + `host-chat-manifest.sig` packed inside
//!   `sheprd-acp-<ver>-linux-musl.tar.gz`): Linux `sheprd-acp`
//!
//! Verification runs on the phone in Rust using the pinned Ed25519 release verifying key,
//! so a compromised mirror or interception proxy on the target host cannot forge checksums.

use crate::error::{Error, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::Deserialize;

/// Public Ed25519 release verifying key matching `HERDR_UPDATE_PUBLIC_KEY` (never a secret).
const DEFAULT_RELEASE_PUBLIC_KEY_HEX: &str =
    "3c1723c89e341edf50b155a2c951f6090a4ad77d56c110639c59ad4b0843592f";

const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

pub const SCHEMA_UPDATE: u32 = 1;
pub const SCHEMA_HOST_DAEMON: u32 = 4;
pub const SCHEMA_HOST_CHAT: u32 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedAsset {
    pub version: String,
    pub target: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    schema: u32,
    version: String,
    assets: Vec<RawAsset>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAsset {
    target: String,
    name: String,
    size: u64,
    sha256: String,
}

/// Returns the compile-time `HERDR_UPDATE_PUBLIC_KEY` or the pinned Sheprd release verifying key.
#[must_use]
pub fn release_public_key_hex() -> &'static str {
    option_env!("HERDR_UPDATE_PUBLIC_KEY")
        .filter(|s| s.len() == 64)
        .unwrap_or(DEFAULT_RELEASE_PUBLIC_KEY_HEX)
}

/// Parses `MANIFEST_B64=...` and `SIG_B64=...` emitted by a manifest fetch script and verifies
/// the Ed25519 signature + target asset entry against `key_hex`.
pub fn verify_fetched_manifest_asset(
    stdout: &str,
    expected_schema: u32,
    expected_target: &str,
    expected_version: Option<&str>,
    key_hex: &str,
) -> Result<VerifiedAsset> {
    let mut manifest_b64: Option<&str> = None;
    let mut sig_b64: Option<&str> = None;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("MANIFEST_B64=") {
            manifest_b64 = Some(rest);
        } else if let Some(rest) = trimmed.strip_prefix("SIG_B64=") {
            sig_b64 = Some(rest);
        }
    }
    let manifest_bytes = STANDARD
        .decode(manifest_b64.ok_or_else(|| {
            Error::RemoteFailed("remote host did not return signed release manifest".into())
        })?)
        .map_err(|_| Error::RemoteFailed("invalid base64 in release manifest".into()))?;
    let sig_bytes = STANDARD
        .decode(sig_b64.ok_or_else(|| {
            Error::RemoteFailed("remote host did not return release manifest signature".into())
        })?)
        .map_err(|_| Error::RemoteFailed("invalid base64 in release manifest signature".into()))?;

    verify_manifest_bytes(
        &manifest_bytes,
        &sig_bytes,
        expected_schema,
        expected_target,
        expected_version,
        key_hex,
    )
}

/// Verifies raw manifest JSON bytes + 64-byte Ed25519 signature and selects `expected_target`.
pub fn verify_manifest_bytes(
    manifest_bytes: &[u8],
    sig_bytes: &[u8],
    expected_schema: u32,
    expected_target: &str,
    expected_version: Option<&str>,
    key_hex: &str,
) -> Result<VerifiedAsset> {
    if manifest_bytes.is_empty() || manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(Error::RemoteFailed(
            "signed manifest size out of bounds".into(),
        ));
    }
    let key_raw = decode_hex32(key_hex)?;
    let verifying_key = VerifyingKey::from_bytes(&key_raw)
        .map_err(|_| Error::Internal("invalid release verifying key".into()))?;
    let signature = Signature::from_slice(sig_bytes)
        .map_err(|_| Error::RemoteFailed("release manifest signature has invalid length".into()))?;
    verifying_key
        .verify_strict(manifest_bytes, &signature)
        .map_err(|_| {
            Error::RemoteFailed("release manifest Ed25519 signature verification failed".into())
        })?;

    let manifest: RawManifest = serde_json::from_slice(manifest_bytes)
        .map_err(|e| Error::RemoteFailed(format!("invalid signed manifest JSON: {e}")))?;
    if manifest.schema != expected_schema {
        return Err(Error::RemoteFailed(format!(
            "unexpected signed manifest schema {} (expected {expected_schema})",
            manifest.schema
        )));
    }
    if !is_valid_release_version(&manifest.version) {
        return Err(Error::RemoteFailed(format!(
            "invalid release version '{}' in signed manifest",
            manifest.version
        )));
    }
    if let Some(wanted) = expected_version
        && manifest.version != wanted
    {
        return Err(Error::RemoteFailed(format!(
            "signed manifest version '{}' does not match expected '{wanted}'",
            manifest.version
        )));
    }
    let asset = manifest
        .assets
        .into_iter()
        .find(|a| a.target == expected_target)
        .ok_or_else(|| {
            Error::RemoteFailed(format!(
                "signed release manifest has no build for target {expected_target}"
            ))
        })?;
    if asset.size == 0 || asset.size > MAX_ARCHIVE_BYTES {
        return Err(Error::RemoteFailed(
            "signed asset size out of bounds".into(),
        ));
    }
    if !is_safe_asset_name(&asset.name) {
        return Err(Error::RemoteFailed(format!(
            "signed asset name '{}' is invalid",
            asset.name
        )));
    }
    let _ = decode_hex32(&asset.sha256)?;
    Ok(VerifiedAsset {
        version: manifest.version,
        target: asset.target,
        name: asset.name,
        size: asset.size,
        sha256: asset.sha256,
    })
}

fn decode_hex32(value: &str) -> Result<[u8; 32]> {
    if value.len() != 64 {
        return Err(Error::RemoteFailed("expected 64-char hex digest".into()));
    }
    let mut out = [0u8; 32];
    let bytes = value.as_bytes();
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[idx * 2])?;
        let lo = hex_nibble(bytes[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        _ => Err(Error::RemoteFailed(
            "invalid lowercase hex character".into(),
        )),
    }
}

fn is_valid_release_version(ver: &str) -> bool {
    let Some((date, build)) = ver.split_once('.') else {
        return false;
    };
    date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && !build.is_empty()
        && build.len() <= 8
        && build.bytes().all(|b| b.is_ascii_digit())
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
