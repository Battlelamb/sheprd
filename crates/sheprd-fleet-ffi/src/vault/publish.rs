//! A software key signs both records here. Secure Enclave and Keystore
//! keys stay on the device. With neither input, sign vault_message_b64,
//! pass its raw P-256 signature as vault_signature_b64, then sign the
//! returned draft and use the ordinary seal call.

use crate::{Error, Result, call};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use p256::ecdsa::{SigningKey, VerifyingKey};
use serde::Deserialize;
use serde_json::{Value, json};
use sheprd_credentials::vault::SyncValue;
use sheprd_remote_control::control::fleet::{self, Body, Inserted, VaultKey, sync};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    fleet: String,
    me: String,
    log: String,
    now_ms: u64,
    issued_ms: Option<u64>,
    public_key_b64: String,
    signing_key_b64: Option<SyncValue>,
    vault_signature_b64: Option<String>,
}

impl Publish {
    pub(crate) fn publish(self) -> Result<Value> {
        let me = sync::member(&self.me)?;
        let mut log = call::open(&self.fleet, &self.log, self.now_ms)?;
        let member = log.state().members.get(&me).ok_or(fleet::Error::Signer)?;
        let rev = log
            .state()
            .vault_keys
            .get(&me)
            .map_or(0, |k| k.rev)
            .checked_add(1)
            .ok_or(fleet::Error::Rev)?;
        let key = super::public(&self.public_key_b64)?.to_bytes();
        let issued = self.issued_ms.unwrap_or(self.now_ms);
        match (self.signing_key_b64, self.vault_signature_b64) {
            (Some(_), Some(_)) => Err(fleet::Error::Invalid.into()),
            (Some(encoded), None) => {
                let raw = super::secret::<32>(&encoded)?;
                let signing =
                    SigningKey::from_slice(&raw[..]).map_err(|_| fleet::Error::Signature)?;
                if signing.verifying_key().to_sec1_point(true).as_bytes() != member.bundle.key {
                    return Err(Error::NotMine);
                }
                let record = VaultKey::sign(&log.fleet(), &me, key, rev, &signing)?;
                let op = log
                    .draft(me, issued, Body::VaultKey(record))
                    .sign(&signing)?;
                if log.insert(op.clone(), self.now_ms)? != Inserted::Applied {
                    return Err(fleet::Error::Invalid.into());
                }
                call::published(&log, &me, &op, self.now_ms)
            }
            (None, None) => {
                // The record's signing message is private to control::fleet.
                // The next call verifies these exact bytes with VaultKey::verify.
                let message = [
                    fleet::DOMAIN,
                    b"/vault-key",
                    &log.fleet().0,
                    &me.0,
                    &rev.to_be_bytes(),
                    &key,
                ]
                .concat();
                Ok(json!({ "vault_message_b64": STANDARD.encode(message) }))
            }
            (None, Some(signature)) => {
                let signature = super::decode(&signature, 64)?
                    .try_into()
                    .map_err(|_| fleet::Error::Signature)?;
                let record = VaultKey {
                    key,
                    rev,
                    signature,
                };
                let verifying = VerifyingKey::from_sec1_bytes(&member.bundle.key)
                    .map_err(|_| fleet::Error::Signature)?;
                record.verify(&log.fleet(), &me, &verifying)?;
                let drafts = log.drafts(me, issued, vec![Body::VaultKey(record)], self.now_ms)?;
                call::drafted(drafts)
            }
        }
    }
}
