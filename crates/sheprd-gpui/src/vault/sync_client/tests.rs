//! Three members (a phone and two desktops) syncing through an in-memory
//! daemon outbox with the real seal, merge, and store.

use super::*;
use sheprd_credentials::vault::{NewEntry, Scope};
use std::sync::Mutex;

/// A daemon outbox: envelopes per recipient until acknowledged.
#[derive(Default)]
struct Daemon {
    boxes: Mutex<BTreeMap<String, Vec<SyncEnvelope>>>,
    resync: Mutex<bool>,
}

impl SyncTransport for Daemon {
    fn push(&self, push: &SyncPush) -> Result<SyncPushReply> {
        let mut boxes = self.boxes.lock().unwrap();
        for envelope in &push.envelopes {
            boxes
                .entry(envelope.recipient_member_id.clone())
                .or_default()
                .push(envelope.clone());
        }
        Ok(SyncPushReply {
            accepted: push.envelopes.len(),
            ..SyncPushReply::default()
        })
    }

    fn pull(&self, query: &SyncPullQuery) -> Result<SyncPullReply> {
        let boxes = self.boxes.lock().unwrap();
        let envelopes = boxes
            .get(&query.recipient)
            .map(|held| {
                held.iter()
                    .filter(|envelope| {
                        envelope.seq
                            > query
                                .after_seq
                                .get(&envelope.sender_member_id)
                                .copied()
                                .unwrap_or(0)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        Ok(SyncPullReply {
            envelopes,
            resync_required: std::mem::take(&mut *self.resync.lock().unwrap()),
            more: false,
        })
    }

    fn ack(&self, ack: &SyncAck) -> Result<SyncAckReply> {
        let mut boxes = self.boxes.lock().unwrap();
        let held = boxes.entry(ack.recipient.clone()).or_default();
        let before = held.len();
        held.retain(|envelope| {
            ack.through_seq
                .get(&envelope.sender_member_id)
                .is_none_or(|through| envelope.seq > *through)
        });
        Ok(SyncAckReply {
            freed: before - held.len(),
        })
    }
}

/// A transport that cannot reach its daemon.
struct Offline;

impl SyncTransport for Offline {
    fn push(&self, _: &SyncPush) -> Result<SyncPushReply> {
        Err(Error::SyncTransport("offline".into()))
    }
    fn pull(&self, _: &SyncPullQuery) -> Result<SyncPullReply> {
        Err(Error::SyncTransport("offline".into()))
    }
    fn ack(&self, _: &SyncAck) -> Result<SyncAckReply> {
        Err(Error::SyncTransport("offline".into()))
    }
}

struct Device {
    _dir: tempfile::TempDir,
    store: Arc<VaultStore>,
    key: VaultKey,
    metadata: MetadataKey,
    member: Member,
}

impl Device {
    fn new(seed: char, role: Role) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let metadata = MetadataKey::generate().unwrap();
        let store =
            Arc::new(VaultStore::open(&dir.path().join("vault"), metadata.clone()).unwrap());
        Self {
            _dir: dir,
            store,
            key: VaultKey::generate().unwrap(),
            metadata,
            member: Member {
                id: seed.to_string().repeat(64),
                role,
            },
        }
    }

    fn client(&self) -> SyncClient {
        SyncClient::open(
            Arc::clone(&self.store),
            self.key.clone(),
            self.metadata.clone(),
            self.member.clone(),
        )
        .unwrap()
    }

    fn peer(&self) -> Peer {
        Peer {
            member: self.member.clone(),
            public: self.client().public(),
        }
    }

    fn put(&self, name: &str, scope: Scope, value: &str) -> Entry {
        self.store
            .put(
                &self.key,
                NewEntry {
                    name: name.to_owned(),
                    scope,
                    ..NewEntry::default()
                },
                &SecretString::from(value.to_owned()),
                10,
            )
            .unwrap()
    }

    fn value(&self, name: &str) -> Option<String> {
        self.store
            .reveal(&self.key, name)
            .unwrap()
            .map(|value| value.expose_secret().to_owned())
    }
}

fn computers(ids: &[&Device]) -> Scope {
    Scope {
        any_computer: false,
        computers: ids.iter().map(|device| device.member.id.clone()).collect(),
        repositories: Vec::new(),
    }
}

#[test]
fn a_phone_entry_reaches_both_desktops_and_a_narrowed_scope_revokes_it() {
    let daemon = Daemon::default();
    let (phone, a, b) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
        Device::new('b', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer(), b.peer()];
    let mut from_phone = phone.client();
    let entry = phone.put("SHARED_TOKEN", computers(&[&a, &b]), "v1");
    assert_eq!(
        from_phone.record_upsert(&entry, &peers, 20).unwrap(),
        Recorded::Queued(2)
    );
    assert_eq!(from_phone.flush(&daemon).unwrap(), 2);

    for desktop in [&a, &b] {
        let report = desktop.client().sync(&daemon, &peers, 30).unwrap();
        assert_eq!((report.pull.opened, report.pull.applied), (1, 1));
        // Sealed again under each desktop's own key.
        assert_eq!(desktop.value("SHARED_TOKEN").as_deref(), Some("v1"));
        let held = desktop.store.find("SHARED_TOKEN").unwrap().unwrap();
        assert_eq!(held.id, entry.id);
        assert_ne!(held.sealed, entry.sealed);
    }

    // The phone narrows the scope to A, with a new value: A gets the
    // update, B a revocation.
    let narrowed = phone.put("SHARED_TOKEN", computers(&[&a]), "v2");
    assert_eq!(
        from_phone.record_upsert(&narrowed, &peers, 40).unwrap(),
        Recorded::Queued(2)
    );
    from_phone.sync(&daemon, &peers, 40).unwrap();
    a.client().sync(&daemon, &peers, 50).unwrap();
    b.client().sync(&daemon, &peers, 50).unwrap();
    assert_eq!(a.value("SHARED_TOKEN").as_deref(), Some("v2"));
    assert_eq!(b.value("SHARED_TOKEN"), None);

    // Reopened, A rebuilds the tree from its sealed state file.
    let reopened = a.client();
    let head = reopened
        .replica()
        .tree(&entry.id)
        .unwrap()
        .winner()
        .unwrap();
    assert_eq!(head.version.counter, 2);
    assert_eq!(reopened.state().applied_seq[&phone.member.id], 2);

    // A tombstone from the phone removes it from A; B, already revoked,
    // hears nothing more.
    let deleted = phone.store.find("SHARED_TOKEN").unwrap().unwrap();
    assert_eq!(
        from_phone.record_delete(&deleted, &peers, 60).unwrap(),
        Recorded::Queued(1)
    );
    from_phone.flush(&daemon).unwrap();
    a.client().sync(&daemon, &peers, 70).unwrap();
    assert_eq!(a.value("SHARED_TOKEN"), None);
}

#[test]
fn a_desktop_change_is_a_proposal_on_the_phone_and_others_stay_local() {
    let daemon = Daemon::default();
    let (phone, a, b) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
        Device::new('b', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer(), b.peer()];
    let mut from_a = a.client();
    let own = a.put("A_ONLY", Scope::only(&a.member.id), "mine");
    // Only phones receive an entry scoped to A alone.
    assert_eq!(
        from_a.record_upsert(&own, &peers, 10).unwrap(),
        Recorded::Queued(1)
    );
    let wide = a.put(
        "WIDE",
        Scope {
            any_computer: true,
            ..Scope::default()
        },
        "x",
    );
    assert_eq!(
        from_a.record_upsert(&wide, &peers, 10).unwrap(),
        Recorded::LocalOnly
    );
    assert_eq!(from_a.sync(&daemon, &peers, 10).unwrap().pushed, 1);

    let mut on_phone = phone.client();
    let report = on_phone.sync(&daemon, &peers, 20).unwrap();
    assert_eq!(report.pull.staged, 1);
    assert_eq!(on_phone.replica().proposals().len(), 1);
    assert_eq!(phone.value("A_ONLY"), None);
    assert_eq!(on_phone.status(3).proposals, 1);
    assert_eq!(b.client().sync(&daemon, &peers, 20).unwrap().pull.opened, 0);
}

#[test]
fn a_resync_asks_phones_for_a_snapshot_and_an_offline_daemon_keeps_the_queue() {
    let daemon = Daemon::default();
    let (phone, a) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer()];
    *daemon.resync.lock().unwrap() = true;
    let mut client = a.client();
    client.sync(&daemon, &peers, 10).unwrap();
    let status = client.status(peers.len());
    assert!(status.resync_required);
    assert_eq!(status.pending, 0);
    let boxes = daemon.boxes.lock().unwrap();
    let asked = &boxes[&phone.member.id];
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].kind, SyncKind::ResyncRequest);
    drop(boxes);

    let own = a.put("A_ONLY", Scope::only(&a.member.id), "mine");
    client.record_upsert(&own, &peers, 20).unwrap();
    assert!(client.sync(&Offline, &peers, 30).is_err());
    let status = a.client().status(peers.len());
    assert_eq!(status.pending, 1);
    assert_eq!(status.last.map(|last| last.ok), Some(false));
}

#[test]
fn an_unknown_sender_or_a_forged_header_is_dropped() {
    let daemon = Daemon::default();
    let (phone, a, stranger) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
        Device::new('f', Role::Phone),
    );
    let peers = vec![phone.peer(), a.peer(), stranger.peer()];
    let entry = stranger.put("FROM_STRANGER", computers(&[&a]), "x");
    let mut from_stranger = stranger.client();
    from_stranger.record_upsert(&entry, &peers, 10).unwrap();
    from_stranger.flush(&daemon).unwrap();
    // A no longer lists the stranger.
    let known = vec![phone.peer(), a.peer()];
    let report = a.client().sync(&daemon, &known, 20).unwrap();
    assert_eq!((report.pull.opened, report.pull.rejected), (0, 1));
    assert_eq!(a.value("FROM_STRANGER"), None);

    // A header that claims another sender than the seal is refused.
    let entry = phone.put("FORGED", computers(&[&a]), "x");
    let mut from_phone = phone.client();
    from_phone.record_upsert(&entry, &known, 30).unwrap();
    let mut boxes = daemon.boxes.lock().unwrap();
    let mut forged = from_phone.state().outbound[0].clone();
    forged.seq = 1;
    forged.sender_member_id = stranger.member.id.clone();
    boxes.clear();
    boxes.entry(a.member.id.clone()).or_default().push(forged);
    drop(boxes);
    let report = a.client().sync(&daemon, &peers, 40).unwrap();
    assert_eq!((report.pull.opened, report.pull.rejected), (0, 1));
    assert_eq!(a.value("FORGED"), None);
}

#[cfg(unix)]
#[test]
fn the_state_file_is_private_and_sealed() {
    use std::os::unix::fs::PermissionsExt as _;
    let (phone, a) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer()];
    let own = a.put("PRIVATE_NAME", Scope::only(&a.member.id), "plain-value-xyz");
    let mut client = a.client();
    client.record_upsert(&own, &peers, 10).unwrap();
    client.save().unwrap();
    let path = a.store.dir().join(STATE_FILE);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("plain-value-xyz") && !text.contains("PRIVATE_NAME"));
    // Another metadata key cannot read it.
    assert!(SyncState::load(a.store.dir(), &MetadataKey::generate().unwrap()).is_err());
}

/// Seals `payload` from `from` to `to` as its `seq`th envelope and leaves
/// it on the daemon, as a member running other code could.
fn send(daemon: &Daemon, from: &Device, to: &Device, seq: u64, payload: &SyncPayload) {
    let secret = from.store.ensure_recipient(&from.key).unwrap();
    let to_public = to.client().public();
    let sealed = seal_update(
        &Sender {
            member_id: &from.member.id,
            secret: &secret,
        },
        seq,
        &[Recipient {
            member_id: &to.member.id,
            public: &to_public,
        }],
        payload,
    )
    .unwrap();
    let envelope = SyncEnvelope {
        id: uuid::Uuid::new_v4().simple().to_string(),
        sender_member_id: from.member.id.clone(),
        recipient_member_id: to.member.id.clone(),
        seq,
        created_secs: 1,
        kind: SyncKind::Entry,
        ciphertext_b64: STANDARD.encode(serde_json::to_vec(&sealed).unwrap()),
    };
    daemon
        .push(&SyncPush {
            envelopes: vec![envelope],
        })
        .unwrap();
}

fn revoking(entry_id: &str, counter: u64, member: &str) -> SyncPayload {
    SyncPayload {
        revocations: vec![Revocation {
            entry_id: entry_id.to_owned(),
            version: Version {
                counter,
                member: member.to_owned(),
            },
            at: 1,
        }],
        ..SyncPayload::default()
    }
}

#[test]
fn a_desktop_or_a_forged_member_cannot_revoke_anothers_entry() {
    let daemon = Daemon::default();
    let (phone, a, b) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
        Device::new('b', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer(), b.peer()];
    let entry = phone.put("SHARED_TOKEN", computers(&[&a, &b]), "v1");
    let mut from_phone = phone.client();
    from_phone.record_upsert(&entry, &peers, 10).unwrap();
    from_phone.flush(&daemon).unwrap();
    a.client().sync(&daemon, &peers, 20).unwrap();
    assert_eq!(a.value("SHARED_TOKEN").as_deref(), Some("v1"));

    // Desktop B revokes in its own name, at u64::MAX and at the next
    // counter, then signs one as the phone.
    send(
        &daemon,
        &b,
        &a,
        1,
        &revoking(&entry.id, u64::MAX, &b.member.id),
    );
    send(&daemon, &b, &a, 2, &revoking(&entry.id, 2, &b.member.id));
    send(
        &daemon,
        &b,
        &a,
        3,
        &revoking(&entry.id, 2, &phone.member.id),
    );
    let report = a.client().sync(&daemon, &peers, 30).unwrap();
    assert_eq!((report.pull.opened, report.pull.rejected), (3, 3));
    assert_eq!(a.value("SHARED_TOKEN").as_deref(), Some("v1"));
    let reopened = a.client();
    assert!(reopened.replica().tree(&entry.id).is_some());
    assert!(
        !reopened
            .state()
            .log
            .iter()
            .any(|logged| matches!(logged, Logged::Revocation { .. }))
    );

    // The phone itself cannot jump to u64::MAX or sign as another member.
    send(
        &daemon,
        &phone,
        &a,
        2,
        &revoking(&entry.id, u64::MAX, &phone.member.id),
    );
    send(
        &daemon,
        &phone,
        &a,
        3,
        &revoking(&entry.id, 2, &b.member.id),
    );
    let report = a.client().sync(&daemon, &peers, 40).unwrap();
    assert_eq!(report.pull.rejected, 2);
    assert_eq!(a.value("SHARED_TOKEN").as_deref(), Some("v1"));

    assert!(a.client().replica().tree(&entry.id).is_some());
}

/// Counts acknowledgements, passing everything to the daemon.
struct Acks<'a> {
    daemon: &'a Daemon,
    acks: Mutex<usize>,
}

impl SyncTransport for Acks<'_> {
    fn push(&self, push: &SyncPush) -> Result<SyncPushReply> {
        self.daemon.push(push)
    }
    fn pull(&self, query: &SyncPullQuery) -> Result<SyncPullReply> {
        self.daemon.pull(query)
    }
    fn ack(&self, ack: &SyncAck) -> Result<SyncAckReply> {
        *self.acks.lock().unwrap() += 1;
        self.daemon.ack(ack)
    }
}

#[test]
fn a_pull_whose_writes_fail_is_never_acknowledged() {
    let daemon = Daemon::default();
    let (phone, a) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer()];
    let entry = phone.put("SHARED_TOKEN", computers(&[&a]), "v1");
    let mut from_phone = phone.client();
    from_phone.record_upsert(&entry, &peers, 10).unwrap();
    from_phone.flush(&daemon).unwrap();

    let transport = Acks {
        daemon: &daemon,
        acks: Mutex::new(0),
    };
    let mut client = a.client();
    // A directory where the records file goes: the records cannot be
    // read or replaced.
    let records = a.store.dir().join("records.enc");
    std::fs::create_dir(&records).unwrap();
    std::fs::write(records.join("squatter"), b"x").unwrap();
    let failed = client.pull(&transport, &peers, 20);
    std::fs::remove_dir_all(&records).unwrap();
    assert!(failed.is_err());
    assert_eq!(*transport.acks.lock().unwrap(), 0);
    assert_eq!(daemon.boxes.lock().unwrap()[&a.member.id].len(), 1);
    // Neither memory nor disk moved past the batch.
    assert!(!client.state().applied_seq.contains_key(&phone.member.id));
    assert!(client.replica().tree(&entry.id).is_none());
    assert!(
        !a.client()
            .state()
            .applied_seq
            .contains_key(&phone.member.id)
    );
    assert_eq!(a.value("SHARED_TOKEN"), None);

    // With the disk back, the same batch lands, then is acknowledged.
    let report = client.pull(&transport, &peers, 30).unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(*transport.acks.lock().unwrap(), 1);
    assert!(daemon.boxes.lock().unwrap()[&a.member.id].is_empty());
    assert_eq!(a.value("SHARED_TOKEN").as_deref(), Some("v1"));
    assert_eq!(a.client().state().applied_seq[&phone.member.id], 1);
}

#[test]
fn compacting_saved_history_preserves_heads_and_continues_version_counters() {
    let daemon = Daemon::default();
    let (phone, a) = (
        Device::new('1', Role::Phone),
        Device::new('a', Role::Desktop),
    );
    let peers = vec![phone.peer(), a.peer()];
    let mut from_phone = phone.client();
    let mut entry = phone.put("ROTATED", computers(&[&a]), "v1");
    from_phone.record_upsert(&entry, &peers, 10).unwrap();
    for version in 2..=5 {
        entry = phone.put("ROTATED", computers(&[&a]), &format!("v{version}"));
        from_phone
            .record_upsert(&entry, &peers, 10 * version)
            .unwrap();
    }
    // Compact down below the current 5-entry log, save, and reopen.
    from_phone.compact_for_test(2).unwrap();
    from_phone.save().unwrap();
    from_phone.flush(&daemon).unwrap();

    let mut reopened = phone.client();
    let head = reopened
        .replica()
        .tree(&entry.id)
        .unwrap()
        .winner()
        .unwrap();
    assert_eq!(head.version.counter, 5);

    // A sixth update after compaction builds cleanly on version 5 instead of restarting at 1.
    let sixth = phone.put("ROTATED", computers(&[&a]), "v6");
    reopened.record_upsert(&sixth, &peers, 60).unwrap();
    reopened.flush(&daemon).unwrap();
    a.client().sync(&daemon, &peers, 70).unwrap();
    assert_eq!(a.value("ROTATED").as_deref(), Some("v6"));
    assert_eq!(
        a.client()
            .replica()
            .tree(&entry.id)
            .unwrap()
            .winner()
            .unwrap()
            .version
            .counter,
        6
    );
}

#[test]
fn compacting_saved_history_preserves_waiting_updates_and_desktop_owner_checks() {
    use secrecy::zeroize::Zeroizing;
    use sheprd_credentials::vault::{CredentialOrigin, SyncMode, SyncValue};

    let daemon = Daemon::default();
    let (phone, rogue, victim) = (
        Device::new('1', Role::Phone),
        Device::new('b', Role::Desktop),
        Device::new('a', Role::Desktop),
    );
    let peers = vec![phone.peer(), rogue.peer(), victim.peer()];

    // Construct v1 and v2 for an entry and deliver v2 before v1 so v2 waits
    // on its missing parent.
    let v1 = EntryUpdate {
        entry_id: "out-of-order".to_owned(),
        version: Version {
            counter: 1,
            member: phone.member.id.clone(),
        },
        parent: None,
        body: UpdateBody::Upsert {
            name: "OUT_OF_ORDER".to_owned(),
            label: String::new(),
            note: String::new(),
            scope: computers(&[&victim]),
            default_destination: None,
            origin: CredentialOrigin::default(),
            sync: SyncMode::default(),
            value: SyncValue::new(Zeroizing::new("v1".to_owned())),
        },
    };
    let v2 = EntryUpdate {
        entry_id: "out-of-order".to_owned(),
        version: Version {
            counter: 2,
            member: phone.member.id.clone(),
        },
        parent: Some(v1.version.clone()),
        body: UpdateBody::Upsert {
            name: "OUT_OF_ORDER".to_owned(),
            label: String::new(),
            note: String::new(),
            scope: computers(&[&victim]),
            default_destination: None,
            origin: CredentialOrigin::default(),
            sync: SyncMode::default(),
            value: SyncValue::new(Zeroizing::new("v2".to_owned())),
        },
    };
    send(
        &daemon,
        &phone,
        &victim,
        1,
        &SyncPayload {
            entries: vec![v2],
            ..SyncPayload::default()
        },
    );

    // Deliver an out-of-order rogue desktop tombstone for a shared entry whose
    // phone parent has not arrived yet.
    let shared_parent = EntryUpdate {
        entry_id: "shared-after-compact".to_owned(),
        version: Version {
            counter: 1,
            member: phone.member.id.clone(),
        },
        parent: None,
        body: UpdateBody::Upsert {
            name: "SHARED_AFTER_COMPACT".to_owned(),
            label: "Shared".to_owned(),
            note: String::new(),
            scope: Scope {
                any_computer: true,
                ..Scope::default()
            },
            default_destination: None,
            origin: CredentialOrigin::default(),
            sync: SyncMode::default(),
            value: SyncValue::new(Zeroizing::new("keep-me".to_owned())),
        },
    };
    let rogue_tombstone = EntryUpdate {
        entry_id: "shared-after-compact".to_owned(),
        version: Version {
            counter: 2,
            member: rogue.member.id.clone(),
        },
        parent: Some(shared_parent.version.clone()),
        body: UpdateBody::Tombstone { at: 25 },
    };
    send(
        &daemon,
        &rogue,
        &victim,
        1,
        &SyncPayload {
            entries: vec![rogue_tombstone],
            ..SyncPayload::default()
        },
    );

    // Victim pulls both out-of-order updates, compacts below current log size,
    // saves, and reopens.
    let mut on_victim = victim.client();
    let report = on_victim.pull(&daemon, &peers, 30).unwrap();
    assert_eq!((report.opened, report.applied, report.rejected), (2, 2, 0));
    assert_eq!(on_victim.replica().waiting_updates().len(), 2);
    on_victim.compact_for_test(0).unwrap();
    on_victim.save().unwrap();

    // Reopen and verify both waiting updates survived compaction.
    let mut reopened = victim.client();
    assert_eq!(reopened.replica().waiting_updates().len(), 2);

    // Deliver both missing parents after reopening the victim client.
    send(
        &daemon,
        &phone,
        &victim,
        2,
        &SyncPayload {
            entries: vec![v1, shared_parent],
            ..SyncPayload::default()
        },
    );

    reopened.pull(&daemon, &peers, 40).unwrap();

    // The legitimate waiting update v2 attached as soon as v1 arrived after reopen.
    assert_eq!(victim.value("OUT_OF_ORDER").as_deref(), Some("v2"));
    // The rogue desktop tombstone kept its desktop role across compaction and
    // was dropped when the shared parent arrived.
    assert_eq!(
        victim.value("SHARED_AFTER_COMPACT").as_deref(),
        Some("keep-me")
    );
}
