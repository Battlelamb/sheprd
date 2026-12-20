//! Opaque sample ciphertext and a fictitious token. Check field order,
//! spelling, optional fields, and encodings against the daemon's serializers.

use serde::{Deserialize, Serialize};
use sheprd_remote_control::control::vault::{
    lease::{LeaseGrant, LeaseRequest},
    sync::{
        SyncAck, SyncAckReply, SyncPullQuery, SyncPullReply, SyncPush, SyncPushReply, sender_seqs,
    },
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Vectors {
    sync_push: SyncPush,
    sync_push_reply: SyncPushReply,
    sync_pull_query: SyncPullQuery,
    sync_pull_reply: SyncPullReply,
    sync_ack: SyncAck,
    sync_ack_reply: SyncAckReply,
    lease_request: LeaseRequest,
    lease_grant: LeaseGrant,
}

#[test]
fn vault_sync_and_lease_wire_bytes() {
    let bytes = include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../ios/SheprdRemoteCore/Tests/SheprdRemoteCoreTests/Fixtures/vault/sync-v1.json"
    ));
    let v: Vectors = serde_json::from_slice(bytes).unwrap();
    v.sync_push.check().unwrap();
    assert_eq!(v.sync_push.envelopes, v.sync_pull_reply.envelopes);
    assert_eq!(v.sync_push_reply.accepted, v.sync_ack_reply.freed);
    let after = sender_seqs(&v.sync_pull_query.after_seq).unwrap();
    let through = sender_seqs(&v.sync_ack.through_seq).unwrap();
    for envelope in &v.sync_pull_reply.envelopes {
        let sender = envelope.sender().unwrap();
        assert!(after[&sender] < envelope.seq && envelope.seq <= through[&sender]);
        assert_eq!(envelope.recipient_member_id, v.sync_pull_query.recipient);
        assert_eq!(envelope.recipient_member_id, v.sync_ack.recipient);
    }
    assert!(v.lease_request.valid() && v.lease_grant.valid());
    let mut encoded = serde_json::to_vec_pretty(&v).unwrap();
    encoded.push(b'\n');
    assert!(encoded == bytes);
}
