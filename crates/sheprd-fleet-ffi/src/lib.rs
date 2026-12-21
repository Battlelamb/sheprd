//! The fleet log for iOS and Android (`docs/relay-plan.md`, Fleet, phase 5),
//! so the phone keeps its own copy, replays and checks it with the same
//! rules as every computer, and signs only on what that replay supports.
//!
//! The app holds the log's bytes (`saved::encode`, in its container) and
//! passes them with each call; nothing is kept here between calls, so no
//! state or handle crosses the interface. A call is one JSON request
//! ([`Call`]) and one JSON answer, `{"ok": …}` or `{"error": …}`, through
//! the two C functions in [`abi`]. Reading the bytes back checks every
//! operation again, so a file changed in the container computes nothing a
//! signature does not back.
//!
//! # Vault calls
//!
//! Both mobile entry points use these JSON calls. Fields ending in
//! `_b64` use standard padded base64. Fleet logs and operation bytes
//! retain their base64url encoding. Never log requests or responses.
//!
//! * `vault_xwing_generate` returns `public_key_b64` and `secret_key_b64`.
//!   Seal the secret under the device vault key before saving it.
//! * `fleet_publish_vault_key` takes `fleet`, `me`, `log`, `now_ms`,
//!   `public_key_b64` and optionally `issued_ms`. With a raw P-256
//!   `signing_key_b64` it returns a replay result plus signed `ops`.
//!   For hardware keys omit the signing key, sign the decoded
//!   `vault_message_b64`, then repeat with the 64-byte signature as
//!   `vault_signature_b64`. Sign the returned drafts and call `seal`.
//!   Publish only once the whole fleet supports vault keys (level 4).
//! * `vault_seal_update` takes `sender_member_id`, `sender_secret_key_b64`,
//!   `sequence`, a [payload](sheprd_credentials::vault::SyncPayload) and
//!   `recipients` with `member_id` and `public_key_b64`. Group only peers
//!   entitled to every entry and sharing the same next sequence. Send
//!   `envelope_b64` as the daemon envelope's `ciphertext_b64`.
//! * `vault_open_update` takes `recipient_member_id`, `secret_key_b64`,
//!   `envelope_b64`, the outer envelope's `sender_member_id` and `seq`
//!   (as `sequence`), and `sender_public_key_b64` from that sender's
//!   `status.view.members[].vault_key_b64` in the verified fleet replay.
//!   The result contains `sender_member_id` and `payload`.
//! * `vault_merge_updates` takes `updates` (open results), `now_secs`,
//!   `members` with `id`, `role` (phone, desktop, headless) and optional
//!   SEC1 P-256 `device_key_b64` for verifying raw delivery signatures.
//!   Start `replica_state` with just `me` (the local member ID). Pass back
//!   the returned state unchanged. It includes version history and a map
//!   of winning versions. The answer also gives the `applied` count,
//!   `rejected` entries with reasons and `proposals` to queue separately
//!   for approval. State and proposals contain plaintext. Authenticate
//!   and encrypt both locally before storage.
//!
//! The same interface also draws a chat's Mermaid and DOT fences
//! ([`Call::Diagram`]) with the desktop's diagram crate, so the phone needs
//! no second library for them.

pub mod abi;
mod call;
mod diagram;
mod error;
#[cfg(target_os = "android")]
pub mod jni;
mod vault;

pub use call::{Call, Draft, MAX_BODIES, MAX_SYNC_OPS, respond};
pub use error::{Error, Result};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
