use crate::vault::{
    EntryUpdate, Envelope, Error, Recipient, SEGMENT_LEN, Scope, Sender, SyncPayload, SyncValue,
    UpdateBody, Version, XWingPublicKey, XWingSecretKey, open_update, seal_update,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

pub(super) fn upsert(
    entry: &str,
    counter: u64,
    member: &str,
    parent: Option<Version>,
    value: &str,
) -> EntryUpdate {
    EntryUpdate {
        entry_id: entry.to_owned(),
        version: Version {
            counter,
            member: member.to_owned(),
        },
        parent,
        body: UpdateBody::Upsert {
            name: "API_KEY".to_owned(),
            label: String::new(),
            note: String::new(),
            scope: Scope {
                any_computer: true,
                ..Scope::default()
            },
            default_destination: None,
            origin: Default::default(),
            sync: Default::default(),
            value: SyncValue::new(Zeroizing::new(value.to_owned())),
        },
    }
}

fn payload(value: &str) -> SyncPayload {
    SyncPayload {
        entries: vec![upsert("e1", 1, "phone-a", None, value)],
        ..SyncPayload::default()
    }
}

struct Members {
    phone: XWingSecretKey,
    mac: XWingSecretKey,
    vm: XWingSecretKey,
}

fn members() -> Members {
    Members {
        phone: XWingSecretKey::generate().unwrap(),
        mac: XWingSecretKey::generate().unwrap(),
        vm: XWingSecretKey::generate().unwrap(),
    }
}

fn seal(m: &Members, payload: &SyncPayload) -> Envelope {
    let (mac, vm) = (m.mac.public(), m.vm.public());
    seal_update(
        &Sender {
            member_id: "phone-a",
            secret: &m.phone,
        },
        7,
        &[
            Recipient {
                member_id: "mac",
                public: &mac,
            },
            Recipient {
                member_id: "vm",
                public: &vm,
            },
        ],
        payload,
    )
    .unwrap()
}

#[test]
fn public_key_and_ciphertext_sizes() {
    let key = XWingSecretKey::generate().unwrap();
    assert_eq!(key.public().to_bytes().len(), 1_216);
    assert_eq!(crate::vault::XWING_PUBLIC_LEN, 1_216);
    assert_eq!(crate::vault::XWING_CIPHERTEXT_LEN, 1_120);
    let restored = XWingSecretKey::from_bytes(&key.to_bytes()).unwrap();
    assert_eq!(restored.public(), key.public());
    assert!(XWingPublicKey::from_bytes(&key.public().to_bytes()).is_ok());
    assert!(XWingPublicKey::from_bytes(&[0; 1_216]).is_err());
    assert!(XWingPublicKey::from_bytes(&[0; 12]).is_err());
}

#[test]
fn every_recipient_opens_and_authenticates_the_sender() {
    let m = members();
    let envelope = seal(&m, &payload("s3cret"));
    let phone = m.phone.public();
    for (id, key) in [("mac", &m.mac), ("vm", &m.vm)] {
        let opened = open_update(&envelope, id, key, &phone).unwrap();
        assert_eq!(opened, payload("s3cret"));
    }
    // Claiming another sender fails.
    let impostor = XWingSecretKey::generate().unwrap().public();
    assert!(matches!(
        open_update(&envelope, "mac", &m.mac, &impostor),
        Err(Error::Open)
    ));
    // Not addressed to this member.
    let other = XWingSecretKey::generate().unwrap();
    assert!(matches!(
        open_update(&envelope, "other", &other, &phone),
        Err(Error::NotRecipient)
    ));
    // Names and values stay inside the seal.
    let wire = serde_json::to_string(&envelope).unwrap();
    assert!(!wire.contains("s3cret") && !wire.contains("API_KEY"));
}

#[test]
fn header_tampering_fails() {
    let m = members();
    let phone = m.phone.public();
    let mut replayed = seal(&m, &payload("v"));
    replayed.sequence = 8;
    assert!(open_update(&replayed, "mac", &m.mac, &phone).is_err());
    let mut stripped = seal(&m, &payload("v"));
    stripped.recipients.retain(|r| r.member_id == "mac");
    assert!(open_update(&stripped, "mac", &m.mac, &phone).is_err());
    let mut swapped = seal(&m, &payload("v"));
    let (a, b) = (
        swapped.recipients[0].kem.clone(),
        swapped.recipients[1].kem.clone(),
    );
    swapped.recipients[0].kem = b;
    swapped.recipients[1].kem = a;
    assert!(open_update(&swapped, "mac", &m.mac, &phone).is_err());
}

#[test]
fn multi_segment_payloads_stream_and_resist_truncation() {
    let m = members();
    let phone = m.phone.public();
    let big = "x".repeat(SEGMENT_LEN * 2 + 17);
    let envelope = seal(&m, &payload(&big));
    let opened = open_update(&envelope, "vm", &m.vm, &phone).unwrap();
    assert_eq!(opened, payload(&big));
    let body = STANDARD.decode(&envelope.payload).unwrap();
    assert!(body.len() > 2 * (SEGMENT_LEN + 16));
    let mut truncated = envelope.clone();
    truncated.payload = STANDARD.encode(&body[..2 * (SEGMENT_LEN + 16)]);
    assert!(open_update(&truncated, "vm", &m.vm, &phone).is_err());
}

#[test]
fn sync_value_debug_is_redacted() {
    let shown = format!("{:?}", upsert("e", 1, "p", None, "topsecret"));
    assert!(!shown.contains("topsecret"));
}
