//! Read the desktop inventory without opening an unlock window or creating
//! keys. Only the metadata slot from the desktop vault is needed here.
use crate::control::protocol::{
    ErrorCode, Response,
    secret::{Reply, VaultEntry},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use secrecy::{ExposeSecret as _, SecretString, zeroize::Zeroizing};
use sheprd_credentials::{
    Entry, Store,
    vault::{Error, MetadataKey, VaultStore},
};
use std::path::Path;

// Same slot as the desktop vault's metadata key. There is deliberately
// no reference to a vault unlock secret, wrapper or recipient key.
const METADATA: Entry<Error> = Entry {
    service: "sheprd-vault",
    account: "metadata-key",
    label: "Sheprd vault metadata key",
    file: c"vault-metadata-key",
    validate: |encoded| decode(encoded).map(drop),
};

fn decode(encoded: &SecretString) -> Result<MetadataKey, Error> {
    let mut bytes = Zeroizing::new([0; 32]);
    let len = STANDARD
        .decode_slice(encoded.expose_secret().trim(), &mut *bytes)
        .map_err(|_| Error::Open)?;
    if len != bytes.len() {
        return Err(Error::Open);
    }
    Ok(MetadataKey::from_bytes(bytes))
}

pub(super) fn read() -> Result<Reply, Response> {
    let config = sheprd_client::local_path::config_dir()
        .map_err(|_| Response::error(ErrorCode::Failed, "No Sheprd config directory"))?;
    inventory(&config.join("vault"), Store::for_policy(false))
        .map_err(|_| Response::error(ErrorCode::Failed, "Cannot read desktop vault metadata"))
}

fn inventory(dir: &Path, policy: Store) -> Result<Reply, Error> {
    // Avoid even consulting the platform keyring before the first save.
    let exists = |file: &str| {
        let path = dir.join(file);
        path.try_exists()
            .map_err(|source| Error::Io { path, source })
    };
    if !exists("records.enc")? && !exists("pending.enc")? {
        return Ok(Reply::Vault {
            entries: Vec::new(),
            pending_count: 0,
        });
    }
    let encoded = sheprd_credentials::read_entry(policy, &METADATA, dir)?.ok_or(Error::Open)?;
    let store = VaultStore::open(dir, decode(&encoded)?)?;
    let entries = store
        .load()?
        .entries
        .into_iter()
        .map(|entry| VaultEntry {
            name: entry.name,
            label: entry.label,
            scope: entry.scope,
            sync: entry.sync,
            origin: entry.origin,
            updated: entry.updated,
            delivery_count: entry.deliveries.len(),
        })
        .collect();
    Ok(Reply::Vault {
        entries,
        pending_count: store.pending()?.len(),
    })
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use sheprd_credentials::vault::{NewEntry, Scope, VaultKey};

    #[test]
    fn reads_only_metadata_without_unlocking_or_creating_a_vault() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("vault");
        assert_eq!(
            inventory(&dir, Store::File).unwrap(),
            Reply::Vault {
                entries: vec![],
                pending_count: 0,
            }
        );
        assert!(!dir.exists());
        let metadata = MetadataKey::generate().unwrap();
        let encoded = SecretString::from(STANDARD.encode(metadata.expose()));
        let store = VaultStore::open(&dir, metadata).unwrap();
        let key = VaultKey::generate().unwrap();
        let entry = NewEntry {
            name: "KEY".into(),
            label: "Example".into(),
            scope: Scope::only("desk"),
            note: "private-note".into(),
            ..Default::default()
        };
        store
            .put(&key, entry, &SecretString::from("private-value"), 17)
            .unwrap();
        store.ensure_recipient(&key).unwrap();
        store
            .enqueue_pending(
                "PENDING",
                &SecretString::from("private-value"),
                sheprd_credentials::vault::CredentialOrigin::Sheprd {
                    feature: "service".into(),
                    account: "account".into(),
                },
                Scope::only("desk"),
                18,
            )
            .unwrap();
        drop(key);
        assert!(inventory(&dir, Store::File).is_err());
        sheprd_credentials::save_entry(Store::File, &METADATA, &dir, Some(&encoded)).unwrap();
        let reply = inventory(&dir, Store::File).unwrap();
        let wire = serde_json::to_string(&reply).unwrap();
        for private in [
            "private-value",
            "private-note",
            "sealed",
            encoded.expose_secret(),
        ] {
            assert!(!wire.contains(private));
        }
        let Reply::Vault {
            entries,
            pending_count,
        } = reply
        else {
            panic!()
        };
        assert_eq!(pending_count, 1);
        assert_eq!(entries[0].name, "KEY");
        assert_eq!(entries[0].label, "Example");
        assert_eq!(entries[0].scope, Scope::only("desk"));
        assert_eq!(entries[0].updated, 17);
    }
}
