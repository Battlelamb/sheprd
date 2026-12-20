#[cfg(unix)]
use crate::vault::CredentialOrigin;
use crate::vault::{
    Error, Member, MetadataKey, NewEntry, Recipient, Role, Route, Scope, Sender, SyncMode,
    SyncPayload, UpdateBody, VaultKey, VaultStore, XWingSecretKey,
    auto_capture::{
        AutoCaptureSink, CapturePolicy, CredentialClass, LEASE_MARKER, capture, capture_to_vault,
        discover_existing_credentials,
    },
    open_update, route_update, seal_update,
};
use secrecy::{ExposeSecret as _, SecretString};
use std::{path::Path, sync::Arc};

fn setup(dir: &Path) -> (AutoCaptureSink, VaultKey) {
    let store = VaultStore::open(&dir.join("vault"), MetadataKey::generate().unwrap()).unwrap();
    let key = VaultKey::generate().unwrap();
    store.ensure_recipient(&key).unwrap();
    (
        AutoCaptureSink {
            store: Arc::new(store),
            device_id: "desktop".into(),
        },
        key,
    )
}

fn policy(class: CredentialClass) -> CapturePolicy {
    CapturePolicy {
        name: "PROVIDER_TOKEN".into(),
        feature: "provider".into(),
        account: "octo".into(),
        class,
    }
}

const ENTRY: crate::Entry<Error> = crate::Entry {
    service: "dev.herdr.gpui.sprites",
    account: "api-token",
    label: "test",
    file: c"sprites-api-token",
    validate: crate::vault::validate_value,
};

#[cfg(unix)]
#[test]
fn registered_saves_keep_working_copy_and_sign_out_clears_both_layers() {
    use crate::{
        Store, read_entry, save_entry,
        vault::auto_capture::{capture_agent_api_key, register_auto_capture},
    };
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    crate::vault::fsio::ensure_private_dir(dir).unwrap();
    let (sink, key) = setup(dir);
    let store = &sink.store;
    let save = |token: Option<&SecretString>| save_entry(Store::File, &ENTRY, dir, token);
    let local = || read_entry(Store::File, &ENTRY, dir).unwrap();
    save(Some(&"local-only".into())).unwrap();
    assert!(store.pending().unwrap().is_empty());

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            register_auto_capture(None);
        }
    }
    let _reset = Reset;
    register_auto_capture(Some(sink.clone()));
    assert!(save(Some(&"  ".into())).is_err());
    assert!(store.pending().unwrap().is_empty());
    save(Some(&"first".into())).unwrap();
    assert_eq!(local().unwrap().expose_secret(), "first");
    assert_eq!(store.pending().unwrap().len(), 1);
    save(None).unwrap();
    assert!(local().is_none());
    assert!(store.pending().unwrap().is_empty());

    save(Some(&"new".into())).unwrap();
    let pending = store.pending().unwrap().pop().unwrap();
    assert_eq!(pending.sync, SyncMode::Replicate);
    assert_eq!(
        pending.origin,
        CredentialOrigin::Sheprd {
            feature: "sprites".into(),
            account: "api-token".into(),
        }
    );
    assert!(store.find(&pending.name).unwrap().is_none());
    store.absorb_pending(&key, 1).unwrap();
    let entry = store.find(&pending.name).unwrap().unwrap();
    assert!(!entry.is_agent_offer_allowed());
    assert!(!entry.origin.is_agent_offer_allowed());
    assert_eq!(
        store
            .reveal(&key, &entry.name)
            .unwrap()
            .unwrap()
            .expose_secret(),
        "new"
    );

    save(Some(&"rotated".into())).unwrap();
    save(None).unwrap();
    save(None).unwrap();
    assert!(local().is_none());
    assert!(store.pending().unwrap().is_empty());
    assert!(store.find(&entry.name).unwrap().is_none());

    // A provider that supports both a PAT and rotating OAuth must never
    // inherit Replicate from an earlier sign-in.
    let gitlab = crate::Entry {
        service: "dev.herdr.gpui.gitlab",
        account: "tokens",
        file: c"gitlab-credentials",
        ..ENTRY
    };
    let save_gitlab = |token| save_entry(Store::File, &gitlab, dir, token);
    let pat = SecretString::from("host\tpat");
    let pair = SecretString::from("host\toauth\taccess\trefresh\t123\tapp");
    save_gitlab(Some(&pat)).unwrap();
    assert_eq!(store.pending().unwrap()[0].sync, SyncMode::Replicate);
    save_gitlab(Some(&pair)).unwrap();
    let queued = store.pending().unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(
        queued[0].sync,
        SyncMode::BrokeredLease {
            refresh_owner: "desktop".into()
        }
    );
    save_gitlab(None).unwrap();
    assert!(store.pending().unwrap().is_empty());

    let oauth = policy(CredentialClass::RotatingOAuth {
        refresh_owner: "desktop".into(),
    });
    capture(
        Store::File,
        &ENTRY,
        dir,
        &oauth,
        Some(&"owner-secret".into()),
    )
    .unwrap();
    assert_eq!(local().unwrap().expose_secret(), "owner-secret");
    assert_eq!(store.pending().unwrap().len(), 1);
    capture(Store::File, &ENTRY, dir, &oauth, None).unwrap();
    assert!(local().is_none());
    assert!(store.pending().unwrap().is_empty());

    capture_agent_api_key("pi", "OPENAI_API_KEY", "first");
    capture_agent_api_key("pi", "OPENAI_API_KEY", "second");
    capture_agent_api_key("pi", "GEMINI_API_KEY", "third");
    capture_agent_api_key("codex", "OPENAI_API_KEY", "fourth");
    let pending = store.pending().unwrap();
    assert_eq!(pending.len(), 3);
    assert_eq!(
        pending[0].origin,
        CredentialOrigin::Sheprd {
            feature: "agent".into(),
            account: "pi".into()
        }
    );
    assert_eq!(pending[0].sync, SyncMode::Replicate);
    store.absorb_pending(&key, 2).unwrap();
    assert_eq!(
        store
            .reveal(&key, &pending[0].name)
            .unwrap()
            .unwrap()
            .expose_secret(),
        "second"
    );
}

#[test]
fn device_identity_is_refused_before_either_write() {
    let temp = tempfile::tempdir().unwrap();
    let (sink, _) = setup(temp.path());
    let device = policy(CredentialClass::DeviceIdentity);
    let token = SecretString::from("local-only");
    assert!(matches!(
        capture(
            crate::Store::File,
            &ENTRY,
            temp.path(),
            &device,
            Some(&token)
        ),
        Err(Error::DeviceKeyNotAllowed)
    ));
    assert!(!temp.path().join("sprites-api-token").exists());
    assert!(matches!(
        capture_to_vault(&sink, &device, Some(&token)),
        Err(Error::DeviceKeyNotAllowed)
    ));
    assert!(sink.store.pending().unwrap().is_empty());
}

#[test]
fn locked_sign_out_cannot_delete_a_user_entry_or_another_account() {
    let temp = tempfile::tempdir().unwrap();
    let (sink, key) = setup(temp.path());
    let policy = policy(CredentialClass::StaticSecret);
    let store = &sink.store;
    let user = store
        .put(
            &key,
            NewEntry {
                name: policy.name.clone(),
                ..Default::default()
            },
            &"mine".into(),
            1,
        )
        .unwrap();
    assert!(user.is_agent_offer_allowed());
    capture_to_vault(&sink, &policy, Some(&"theirs".into())).unwrap();
    assert_eq!(
        store.absorb_pending(&key, 2).unwrap().conflicts,
        std::slice::from_ref(&policy.name)
    );
    let other = CapturePolicy {
        account: "other".into(),
        ..policy.clone()
    };
    capture_to_vault(&sink, &other, None).unwrap();
    assert_eq!(store.pending().unwrap().len(), 1);
    capture_to_vault(&sink, &policy, None).unwrap();
    assert!(store.pending().unwrap().is_empty());
    assert_eq!(store.find(&policy.name).unwrap(), Some(user));
}

#[test]
fn brokered_lease_promotes_and_syncs_only_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let (sink, key) = setup(temp.path());
    let policy = policy(CredentialClass::RotatingOAuth {
        refresh_owner: "desktop".into(),
    });
    let sync = SyncMode::BrokeredLease {
        refresh_owner: "desktop".into(),
    };
    let raw = "refresh-must-stay-on-owner";
    capture_to_vault(&sink, &policy, Some(&raw.into())).unwrap();
    let store = &sink.store;
    assert_eq!(store.pending().unwrap()[0].sync, sync);
    store.absorb_pending(&key, 1).unwrap();
    let entry = store.find(&policy.name).unwrap().unwrap();
    assert_eq!(entry.sync, sync);
    assert!(!entry.is_agent_offer_allowed());
    let opened = store.reveal(&key, &entry.name).unwrap().unwrap();
    assert_eq!(opened.expose_secret(), LEASE_MARKER);

    let peer = Member {
        id: "peer".into(),
        role: Role::Desktop,
    };
    let update = |text: &str| {
        let mut update = super::sync::upsert(&entry.id, 1, "desktop", None, text);
        if let UpdateBody::Upsert {
            sync,
            origin,
            scope,
            ..
        } = &mut update.body
        {
            *sync = entry.sync.clone();
            *origin = entry.origin.clone();
            *scope = Scope::only("peer");
        }
        update
    };
    let owner = store.recipient_secret(&key).unwrap();
    let recipient = XWingSecretKey::generate().unwrap();
    let seal = |entry| {
        seal_update(
            &Sender {
                member_id: "desktop",
                secret: &owner,
            },
            1,
            &[Recipient {
                member_id: &peer.id,
                public: &recipient.public(),
            }],
            &SyncPayload {
                entries: vec![entry],
                ..Default::default()
            },
        )
    };
    let metadata = update(opened.expose_secret());
    assert_eq!(route_update(&metadata, None, &peer), Route::Send);
    assert_eq!(
        route_update(
            &metadata,
            None,
            &Member {
                id: "other".into(),
                role: Role::Desktop
            }
        ),
        Route::Skip
    );
    let envelope = seal(metadata.clone()).unwrap();
    let payload = open_update(&envelope, &peer.id, &recipient, &owner.public()).unwrap();
    assert_eq!(payload.entries, [metadata]);
    assert!(!serde_json::to_string(&payload).unwrap().contains(raw));
    assert_eq!(route_update(&update(raw), None, &peer), Route::Skip);
    assert!(matches!(
        seal(update(raw)),
        Err(Error::LeaseValueNotAllowed)
    ));
}

#[test]
fn discovery_is_metadata_only_and_brokers_mixed_records() {
    use crate::vault::fsio::replace_private;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    replace_private(&dir.join("sprites-api-token"), b"hidden-value").unwrap();
    replace_private(
        &dir.join("gitlab-credentials"),
        b"host\tpat\nother\toauth\taccess\thidden-refresh\t123\tapp",
    )
    .unwrap();
    replace_private(
        &dir.join("review-credentials"),
        br#"{"test":{"refresh_token":"hidden-refresh"}}"#,
    )
    .unwrap();
    replace_private(
        &dir.join("agent-env/pi.env"),
        b"OPENAI_API_KEY=hidden-one\nGEMINI_API_KEY=hidden-two\nOTHER=ignored\n",
    )
    .unwrap();
    replace_private(&dir.join("vault-key"), b"never").unwrap();
    let found = discover_existing_credentials(dir, "desktop", |_| crate::Store::File).unwrap();
    assert_eq!(found.len(), 5);
    assert!(!format!("{found:?}").contains("hidden"));
    assert_eq!(
        found
            .iter()
            .filter(|p| p.feature == "agent" && p.account == "pi")
            .count(),
        2
    );
    for feature in ["gitlab", "reviews"] {
        let policy = found.iter().find(|p| p.feature == feature).unwrap();
        assert_eq!(
            policy.class,
            CredentialClass::RotatingOAuth {
                refresh_owner: "desktop".into()
            }
        );
    }
    assert!(
        found
            .iter()
            .any(|p| p.feature == "sprites" && p.class == CredentialClass::StaticSecret)
    );
    assert!(!dir.join("vault").exists());
}
