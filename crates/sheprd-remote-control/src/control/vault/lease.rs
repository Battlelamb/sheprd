//! A short-lived OAuth access token a computer asks for in place of a
//! stored secret (`docs/mobile-secret-vault-plan.md`, Later). Wire types
//! only: no daemon brokers leases yet. A grant's token never shows in
//! `Debug` output and is never logged.

use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Deserializer, Serialize, Serializer, ser::SerializeStruct as _};

/// The longest entry id.
pub const MAX_LEASE_ENTRY_ID: usize = 64;
/// The longest access token a grant carries.
pub const MAX_ACCESS_TOKEN: usize = 16 * 1024;
/// The largest lease request or grant body.
pub const MAX_LEASE_BODY: usize = 32 * 1024;

/// A computer asks for a token for one entry, saying which earlier token
/// its service refused, if any, so the broker refreshes rather than
/// handing it back.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct LeaseRequest {
    pub entry_id: String,
    #[serde(
        default,
        with = "hex32_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub rejected_token_id: Option<[u8; 32]>,
}

impl LeaseRequest {
    #[must_use]
    pub fn valid(&self) -> bool {
        !self.entry_id.is_empty()
            && self.entry_id.len() <= MAX_LEASE_ENTRY_ID
            && self
                .entry_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    }
}

/// A token, until when, and its id (a hash the broker chose, never the
/// token itself), which a later [`LeaseRequest`] names if it is refused.
pub struct LeaseGrant {
    pub access_token: SecretString,
    pub expires_at_secs: u64,
    pub token_id: [u8; 32],
}

impl LeaseGrant {
    #[must_use]
    pub fn valid(&self) -> bool {
        let token = self.access_token.expose_secret();
        !token.is_empty() && token.len() <= MAX_ACCESS_TOKEN
    }
}

impl std::fmt::Debug for LeaseGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LeaseGrant")
            .field("access_token", &"[redacted]")
            .field("expires_at_secs", &self.expires_at_secs)
            .field("token_id", &hex(&self.token_id))
            .finish()
    }
}

impl Serialize for LeaseGrant {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut grant = serializer.serialize_struct("LeaseGrant", 3)?;
        grant.serialize_field("access_token", self.access_token.expose_secret())?;
        grant.serialize_field("expires_at_secs", &self.expires_at_secs)?;
        grant.serialize_field("token_id", &hex(&self.token_id))?;
        grant.end()
    }
}

impl<'de> Deserialize<'de> for LeaseGrant {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            access_token: SecretString,
            expires_at_secs: u64,
            token_id: String,
        }
        let wire = Wire::deserialize(deserializer)?;
        let token_id = unhex(&wire.token_id)
            .ok_or_else(|| serde::de::Error::custom("token_id is not 64 hex digits"))?;
        Ok(Self {
            access_token: wire.access_token,
            expires_at_secs: wire.expires_at_secs,
            token_id,
        })
    }
}

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    crate::control::fleet::OpId::from_hex(text).map(|id| id.0)
}

mod hex32_option {
    use serde::{Deserialize as _, Deserializer, Serializer};

    #[allow(clippy::ref_option)]
    pub(super) fn serialize<S: Serializer>(
        value: &Option<[u8; 32]>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(bytes) => serializer.serialize_str(&super::hex(bytes)),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<[u8; 32]>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| {
                super::unhex(&text).ok_or_else(|| serde::de::Error::custom("not 64 hex digits"))
            })
            .transpose()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_round_trips_and_never_shows_its_token() {
        let grant = LeaseGrant {
            access_token: SecretString::from("not-a-real-token".to_owned()),
            expires_at_secs: 1_800_000_000,
            token_id: [0xab; 32],
        };
        assert!(grant.valid());
        assert!(!format!("{grant:?}").contains("not-a-real-token"));
        let json = serde_json::to_string(&grant).unwrap();
        let back: LeaseGrant = serde_json::from_str(&json).unwrap();
        assert_eq!(back.access_token.expose_secret(), "not-a-real-token");
        assert_eq!(
            (back.expires_at_secs, back.token_id),
            (1_800_000_000, [0xab; 32])
        );
        let bad = json.replace(&"ab".repeat(32), "zz");
        assert!(serde_json::from_str::<LeaseGrant>(&bad).is_err());
    }

    #[test]
    fn a_request_names_a_refused_token_by_id() {
        let request: LeaseRequest = serde_json::from_str(r#"{"entry_id":"e-1"}"#).unwrap();
        assert!(request.valid() && request.rejected_token_id.is_none());
        let request = LeaseRequest {
            entry_id: "e-1".into(),
            rejected_token_id: Some([1; 32]),
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<LeaseRequest>(&json).unwrap(),
            request
        );
        assert!(
            !LeaseRequest {
                entry_id: "../x".into(),
                rejected_token_id: None
            }
            .valid()
        );
    }
}
