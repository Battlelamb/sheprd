//! The outbox: kept, pulled in order, acknowledged, deduplicated, bounded
//! in age and size, and emptied of removed members.

use super::*;
use crate::control::vault::sync::SyncKind;
use base64::{Engine as _, engine::general_purpose::STANDARD};

const NOW: u64 = 1_800_000_000;
const MARKER: &[u8] = b"sealed-update-marker";

fn id(seed: u8) -> MemberId {
    MemberId([seed; 32])
}

fn envelope(sender: u8, recipient: u8, seq: u64, size: usize) -> SyncEnvelope {
    let mut ciphertext = MARKER.to_vec();
    ciphertext.resize(size.max(MARKER.len()), seq as u8);
    SyncEnvelope {
        id: format!("e{sender}-{recipient}-{seq}"),
        sender_member_id: id(sender).to_string(),
        recipient_member_id: id(recipient).to_string(),
        seq,
        created_secs: NOW,
        kind: SyncKind::Entry,
        ciphertext_b64: STANDARD.encode(ciphertext),
    }
}

fn after(pairs: &[(u8, u64)]) -> BTreeMap<MemberId, u64> {
    pairs.iter().map(|(seed, seq)| (id(*seed), *seq)).collect()
}

fn seqs(reply: &SyncPullReply) -> Vec<u64> {
    reply
        .envelopes
        .iter()
        .map(|envelope| envelope.seq)
        .collect()
}

fn outbox() -> (tempfile::TempDir, Outbox) {
    let dir = tempfile::tempdir().unwrap();
    let outbox = Outbox::new(dir.path());
    (dir, outbox)
}

#[test]
fn push_pull_ack_round_trip() {
    #[cfg_attr(not(unix), allow(unused_variables))]
    let (dir, outbox) = outbox();
    let sent: Vec<_> = (1..=3).map(|seq| envelope(1, 2, seq, 100)).collect();
    let reply = outbox.push(sent.clone(), None, NOW).unwrap();
    assert_eq!(reply.accepted, 3);
    let pulled = outbox.pull(&id(2), &after(&[]), None, NOW).unwrap();
    assert_eq!(pulled.envelopes, sent);
    assert!(!pulled.resync_required && !pulled.more);
    // From where the recipient is.
    let pulled = outbox.pull(&id(2), &after(&[(1, 2)]), None, NOW).unwrap();
    assert_eq!(seqs(&pulled), [3]);
    // Nothing for anyone else.
    let other = outbox.pull(&id(3), &after(&[]), None, NOW).unwrap();
    assert!(other.envelopes.is_empty());
    assert_eq!(outbox.ack(&id(2), &after(&[(1, 2)]), None).unwrap(), 2);
    let pulled = outbox.pull(&id(2), &after(&[(1, 2)]), None, NOW).unwrap();
    assert_eq!(seqs(&pulled), [3]);
    assert_eq!(outbox.ack(&id(2), &after(&[(1, 3)]), None).unwrap(), 1);
    // Files are private.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let root = dir.path().join("vault/outbox");
        let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let mailbox = root.join(id(2).to_string());
        let index = std::fs::metadata(mailbox.join("index.json")).unwrap();
        assert_eq!(index.permissions().mode() & 0o777, 0o600);
    }
}

#[test]
fn envelope_files_are_private_and_freed_on_ack() {
    let (dir, outbox) = outbox();
    outbox.push(vec![envelope(1, 2, 1, 10)], None, NOW).unwrap();
    let mailbox = dir.path().join("vault/outbox").join(id(2).to_string());
    let files = || {
        let mut names: Vec<String> = std::fs::read_dir(&mailbox)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    assert_eq!(files().len(), 2);
    #[cfg(unix)]
    for name in files() {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(mailbox.join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    outbox.ack(&id(2), &after(&[(1, 1)]), None).unwrap();
    assert_eq!(files(), ["index.json"]);
}

#[test]
fn duplicates_are_counted_not_kept_twice() {
    let (_dir, outbox) = outbox();
    let first = envelope(1, 2, 1, 10);
    assert_eq!(
        outbox
            .push(vec![first.clone()], None, NOW)
            .unwrap()
            .accepted,
        1
    );
    let mut same_seq = envelope(1, 2, 1, 20);
    same_seq.id = "other".into();
    let reply = outbox
        .push(vec![first.clone(), same_seq], None, NOW)
        .unwrap();
    assert_eq!((reply.accepted, reply.duplicate), (0, 2));
    // Once acknowledged, it is not taken again either.
    outbox.ack(&id(2), &after(&[(1, 1)]), None).unwrap();
    let reply = outbox.push(vec![first], None, NOW).unwrap();
    assert_eq!((reply.accepted, reply.duplicate), (0, 1));
    assert!(
        outbox
            .pull(&id(2), &after(&[]), None, NOW)
            .unwrap()
            .envelopes
            .is_empty()
    );
}

#[test]
fn a_sequence_gap_asks_for_a_resync() {
    let (_dir, outbox) = outbox();
    outbox
        .push(
            vec![envelope(1, 2, 1, 10), envelope(1, 2, 3, 10)],
            None,
            NOW,
        )
        .unwrap();
    let pulled = outbox.pull(&id(2), &after(&[]), None, NOW).unwrap();
    assert_eq!(seqs(&pulled), [1, 3]);
    assert!(pulled.resync_required);
    // A recipient already past the gap sees none.
    let pulled = outbox.pull(&id(2), &after(&[(1, 2)]), None, NOW).unwrap();
    assert!(!pulled.resync_required);
    // Nor does one whose next envelope from this sender starts where it is.
    let (_dir, outbox) = self::outbox();
    outbox.push(vec![envelope(1, 2, 5, 10)], None, NOW).unwrap();
    assert!(
        !outbox
            .pull(&id(2), &after(&[(1, 4)]), None, NOW)
            .unwrap()
            .resync_required
    );
    assert!(
        outbox
            .pull(&id(2), &after(&[(1, 3)]), None, NOW)
            .unwrap()
            .resync_required
    );
}

#[test]
fn envelopes_expire_after_thirty_days() {
    let (_dir, outbox) = outbox();
    outbox.push(vec![envelope(1, 2, 1, 10)], None, NOW).unwrap();
    outbox
        .push(vec![envelope(1, 2, 2, 10)], None, NOW + TTL_SECS)
        .unwrap();
    let late = NOW + TTL_SECS + 1;
    let pulled = outbox.pull(&id(2), &after(&[]), None, late).unwrap();
    assert_eq!(seqs(&pulled), [2]);
    assert!(pulled.resync_required);
    // A recipient that had applied it before it went needs nothing.
    let pulled = outbox.pull(&id(2), &after(&[(1, 1)]), None, late).unwrap();
    assert!(!pulled.resync_required);
    // Acknowledging past what was lost forgets the loss.
    outbox.ack(&id(2), &after(&[(1, 2)]), None).unwrap();
    assert!(
        !outbox
            .pull(&id(2), &after(&[]), None, late)
            .unwrap()
            .resync_required
    );
}

#[test]
fn a_full_mailbox_evicts_its_oldest() {
    let (_dir, outbox) = outbox();
    let size = crate::control::vault::sync::MAX_ENVELOPE_BYTES;
    let count = MAX_RECIPIENT_BYTES / size;
    for chunk in (1..=count as u64).collect::<Vec<_>>().chunks(8) {
        let batch = chunk.iter().map(|seq| envelope(1, 2, *seq, size)).collect();
        assert_eq!(outbox.push(batch, None, NOW).unwrap().accepted, chunk.len());
    }
    assert!(
        !outbox
            .pull(&id(2), &after(&[]), None, NOW)
            .unwrap()
            .resync_required
    );
    // One more, later: the first goes.
    let next = count as u64 + 1;
    outbox
        .push(vec![envelope(1, 2, next, size)], None, NOW + 1)
        .unwrap();
    let pulled = outbox.pull(&id(2), &after(&[]), None, NOW + 1).unwrap();
    assert!(pulled.resync_required);
    assert_eq!(
        pulled.envelopes.first().map(|envelope| envelope.seq),
        Some(2)
    );
    // Pages are bounded; the rest waits.
    assert!(pulled.more);
    assert!(pulled.envelopes.len() <= MAX_PULL_ENVELOPES);
    let bytes: usize = pulled.envelopes.len() * size;
    assert!(bytes <= MAX_PULL_BYTES);
    // From after the eviction, nothing is missing.
    let pulled = outbox
        .pull(&id(2), &after(&[(1, 1)]), None, NOW + 1)
        .unwrap();
    assert!(!pulled.resync_required);
}

#[test]
fn fleet_members_bound_who_sends_and_receives() {
    let (_dir, outbox) = outbox();
    let members = Members {
        live: [id(1), id(2), id(3)].into(),
        recipients: [id(2), id(3)].into(),
    };
    let reply = outbox
        .push(
            vec![
                envelope(1, 2, 1, 10),
                // Recipient without a vault key.
                envelope(2, 1, 1, 10),
                // Sender not in the fleet.
                envelope(9, 2, 1, 10),
                envelope(1, 3, 1, 10),
                envelope(3, 2, 1, 10),
            ],
            Some(&members),
            NOW,
        )
        .unwrap();
    assert_eq!((reply.accepted, reply.dropped_unknown_recipient), (3, 2));
    // 3 is removed: its mailbox and what it sent go at once.
    let after_removal = Members {
        live: [id(1), id(2)].into(),
        recipients: [id(2)].into(),
    };
    let pulled = outbox
        .pull(&id(2), &after(&[]), Some(&after_removal), NOW)
        .unwrap();
    assert_eq!(pulled.envelopes, vec![envelope(1, 2, 1, 10)]);
    let gone = outbox
        .pull(&id(3), &after(&[]), Some(&after_removal), NOW)
        .unwrap();
    assert!(gone.envelopes.is_empty());
    let unfiltered = outbox.pull(&id(3), &after(&[]), None, NOW).unwrap();
    assert!(unfiltered.envelopes.is_empty());
}

#[test]
fn malformed_envelopes_are_refused_whole() {
    let (_dir, outbox) = outbox();
    let mut bad = vec![envelope(1, 2, 1, 10), envelope(1, 2, 0, 10)];
    assert!(matches!(
        outbox.push(bad.clone(), None, NOW),
        Err(Error::Envelope(EnvelopeError::Seq))
    ));
    bad[1] = envelope(2, 2, 1, 10);
    assert!(matches!(
        outbox.push(bad.clone(), None, NOW),
        Err(Error::Envelope(EnvelopeError::SelfAddressed))
    ));
    bad[1] = envelope(1, 2, 2, 10);
    bad[1].ciphertext_b64 = "not base64!".into();
    assert!(outbox.push(bad.clone(), None, NOW).is_err());
    bad[1].ciphertext_b64 =
        STANDARD.encode(vec![1; crate::control::vault::sync::MAX_ENVELOPE_BYTES + 1]);
    assert!(outbox.push(bad.clone(), None, NOW).is_err());
    bad[1] = envelope(1, 2, 2, 10);
    bad[1].id = "../escape".into();
    assert!(outbox.push(bad, None, NOW).is_err());
    assert!(
        outbox
            .pull(&id(2), &after(&[]), None, NOW)
            .unwrap()
            .envelopes
            .is_empty()
    );
}

#[test]
fn debug_output_never_shows_ciphertext() {
    let sealed = envelope(1, 2, 1, 64);
    let shown = format!("{sealed:?}");
    assert!(!shown.contains(&sealed.ciphertext_b64));
    assert!(shown.contains("ciphertext_len"));
    let error = Error::from(EnvelopeError::Ciphertext);
    assert!(!format!("{error:?} {error}").contains(&sealed.ciphertext_b64));
}
