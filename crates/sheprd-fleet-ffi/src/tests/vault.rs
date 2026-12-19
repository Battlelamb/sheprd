use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sheprd_credentials::vault::{
    DeliveryRecord, TOMBSTONE_TTL_SECS, XWING_PUBLIC_LEN, XWING_SECRET_LEN,
};

fn generate() -> Value {
    let pair = ok(&json!({ "call": "vault_xwing_generate" }));
    assert_eq!(bytes(&pair["public_key_b64"]).len(), XWING_PUBLIC_LEN);
    assert_eq!(bytes(&pair["secret_key_b64"]).len(), XWING_SECRET_LEN);
    pair
}

fn bytes(value: &Value) -> Vec<u8> {
    STANDARD.decode(value.as_str().unwrap()).unwrap()
}

fn entry(id: &str, member: &str, counter: u64) -> Value {
    json!({
        "entry_id": id, "version": {"member": member, "counter": counter},
        "parent": (counter > 1).then(|| json!({"member": "a", "counter": counter - 1})),
        "body": {"kind":"upsert", "name":id, "value":"private-test-value",
                 "scope":{"any_computer":true}}
    })
}

fn redacted(request: &Value, secret: &str) {
    let parsed = serde_json::from_value::<Call>(request.clone()).unwrap();
    assert!(!format!("{parsed:?}").contains(secret));
}

// A regression must never dump an unexpected plaintext answer to the test log.
fn fails(request: &Value) {
    let response = call(request);
    assert!(response["error"].is_object() && response["error"]["kind"] != "panicked");
    assert!(!response.to_string().contains("private-test-value"));
}

#[test]
fn xwing_seals_to_multiple_members_and_checks_identity_sequence_and_ciphertext() {
    let (sender, b, c) = (generate(), generate(), generate());
    let mut seal = json!({
        "call":"vault_seal_update", "sender_member_id":"a", "sequence":7,
        "sender_secret_key_b64":sender["secret_key_b64"],
        "payload":{"entries":[entry("TOKEN", "a", 1)]},
        "recipients":[{"member_id":"b", "public_key_b64":b["public_key_b64"]},
                      {"member_id":"c", "public_key_b64":c["public_key_b64"]}]
    });
    redacted(&seal, "private-test-value");
    redacted(&seal, sender["secret_key_b64"].as_str().unwrap());
    let sealed = ok(&seal);
    let mut open = json!({
        "call":"vault_open_update", "recipient_member_id":"b", "sequence":7,
        "sender_member_id":"a", "sender_public_key_b64":sender["public_key_b64"],
        "secret_key_b64":b["secret_key_b64"], "envelope_b64":sealed["envelope_b64"]
    });
    redacted(&open, b["secret_key_b64"].as_str().unwrap());
    let first = ok(&open);
    assert_eq!(first["sender_member_id"], "a");
    assert!(first["payload"]["entries"][0]["body"]["value"] == "private-test-value");
    open["secret_key_b64"] = c["secret_key_b64"].clone();
    fails(&open);
    open["recipient_member_id"] = json!("outsider");
    fails(&open);
    open["recipient_member_id"] = json!("c");
    assert!(ok(&open) == first);
    for (field, value) in [
        ("sender_public_key_b64", b["public_key_b64"].clone()),
        ("sender_member_id", json!("impostor")),
        ("sequence", json!(8)),
        ("secret_key_b64", json!("private-test-value")),
    ] {
        let mut bad = open.clone();
        bad[field] = value;
        fails(&bad);
    }
    let mut envelope: Value = serde_json::from_slice(&bytes(&sealed["envelope_b64"])).unwrap();
    let mut ciphertext = bytes(&envelope["payload"]);
    ciphertext[0] ^= 1;
    envelope["payload"] = json!(STANDARD.encode(ciphertext));
    open["envelope_b64"] = json!(STANDARD.encode(serde_json::to_vec(&envelope).unwrap()));
    fails(&open);

    seal["payload"]["entries"][0]["body"]["sync"] = json!({"kind":"local_only"});
    fails(&seal);
    seal["payload"] = json!({});
    seal["recipients"][1]["member_id"] = json!("b");
    fails(&seal);
}

fn publish(fleet: &Fleet, pair: &Value) -> Value {
    json!({
        "call":"fleet_publish_vault_key", "fleet":fleet.fleet(), "me":fleet.p.hex(),
        "log":log_of(&fleet.replica()), "now_ms":NOW,
        "public_key_b64":pair["public_key_b64"],
    })
}

fn member<'a>(replica: &'a Value, id: &str) -> Option<&'a Value> {
    replica["status"]["view"]["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
}

#[test]
fn publish_replay_rotate_and_remove() {
    let mut fleet = Fleet::new();
    let pair = generate();
    let mut request = publish(&fleet, &pair);
    request["signing_key_b64"] = json!(STANDARD.encode(fleet.a.key.to_bytes()));
    fails(&request);
    request["signing_key_b64"] = json!(STANDARD.encode(fleet.p.key.to_bytes()));
    redacted(&request, request["signing_key_b64"].as_str().unwrap());
    let published = ok(&request);
    assert_eq!(published["applied"], 1);
    assert_eq!(
        member(&published, &fleet.p.hex()).unwrap()["vault_key_b64"],
        pair["public_key_b64"]
    );
    assert!(
        member(&published, &fleet.a.hex())
            .unwrap()
            .get("vault_key_b64")
            .is_none()
    );
    let mut replay = json!({
        "call":"apply", "fleet":fleet.fleet(), "me":fleet.p.hex(), "log":request["log"],
        "ops":published["ops"], "now_ms":NOW
    });
    assert_eq!(ok(&replay)["status"], published["status"]);
    let rotated = generate();
    request["log"] = published["log"].clone();
    request["public_key_b64"] = rotated["public_key_b64"].clone();
    let next = ok(&request);
    assert_eq!(
        member(&next, &fleet.p.hex()).unwrap()["vault_key_b64"],
        rotated["public_key_b64"]
    );
    for response in [&published, &next] {
        let op = sync::decode_ops(
            &serde_json::from_value::<Vec<String>>(response["ops"].clone()).unwrap(),
        )
        .unwrap()
        .remove(0);
        fleet.log.insert(op, NOW).unwrap();
    }
    assert_eq!(fleet.log.state().vault_keys[&fleet.p.id()].rev, 2);
    let removal = fleet.remove(&fleet.a.clone(), &fleet.p.clone());
    replay["log"] = next["log"].clone();
    replay["ops"] = json!(sync::encode_ops([&removal]));
    let removed = ok(&replay);
    assert_eq!(removed["status"]["removed"], true);
    assert!(member(&removed, &fleet.p.hex()).is_none());
    assert!(!removed["status"].to_string().contains("vault_key_b64"));
    request["log"] = removed["log"].clone();
    fails(&request);
}

#[test]
fn external_signer_can_publish_without_exporting_a_key() {
    let fleet = Fleet::new();
    let pair = generate();
    let mut request = publish(&fleet, &pair);
    let message = bytes(&ok(&request)["vault_message_b64"]);
    request["vault_signature_b64"] = json!(STANDARD.encode(raw_signature(&fleet.a.key, &message)));
    fails(&request);
    request["vault_signature_b64"] = json!(STANDARD.encode(raw_signature(&fleet.p.key, &message)));
    let drafted = ok(&request);
    let draft = &drafted["drafts"][0];
    assert_eq!(draft["seq"], 1);
    assert!(draft["parents"].is_array());
    let ops = sign_drafts(&drafted, &fleet.p.key);
    let op = sync::decode_ops(&ops).unwrap().remove(0);
    assert_eq!(draft["id"], op.id().to_string());
    let sealed = ok(&json!({
        "call":"seal", "fleet":fleet.fleet(), "me":fleet.p.hex(), "log":request["log"],
        "now_ms":NOW, "ops":ops
    }));
    assert_eq!(
        member(&sealed, &fleet.p.hex()).unwrap()["vault_key_b64"],
        pair["public_key_b64"]
    );
}

fn merge(me: &str, updates: Value) -> Value {
    json!({
        "call":"vault_merge_updates", "replica_state":{"me":me}, "now_secs":100,
        "members":[{"id":"a","role":"phone"},{"id":"b","role":"phone"},
                   {"id":"mac","role":"desktop"},{"id":"vm","role":"headless"}],
        "updates":updates
    })
}

fn sent(sender: &str, entries: &[Value]) -> Value {
    json!({"sender_member_id":sender,"payload":{"entries":entries}})
}

#[test]
fn merge_keeps_waiting_children_and_losing_branches_across_calls() {
    let root = sent("a", &[entry("TOKEN", "a", 1)]);
    let branch = sent("a", &[entry("TOKEN", "a", 2), entry("TOKEN", "a", 3)]);
    let other = sent("b", &[entry("TOKEN", "b", 2)]);
    let expected = ok(&merge("a", json!([root, branch, other])));
    assert_eq!(expected["applied"], 4);
    let state = &expected["replica_state"];
    assert_eq!(state["winners"]["TOKEN"], json!({"counter":3,"member":"a"}));
    assert_eq!(state["entries"].as_array().unwrap().len(), 4);
    assert!(ok(&merge("a", json!([other, branch, root]))) == expected);
    let waiting = ok(&merge("a", json!([other, branch])));
    assert!(waiting["replica_state"]["winners"]["TOKEN"].is_null());
    let mut request = merge("a", json!([root]));
    request["replica_state"] = waiting["replica_state"].clone();
    redacted(&request, "private-test-value");
    assert!(ok(&request)["replica_state"] == *state);
    request["replica_state"] = state.clone();
    let repeated = ok(&request);
    assert_eq!(repeated["applied"], 0);
    assert!(repeated["replica_state"] == *state);
}

#[test]
fn desktop_changes_wait_for_approval_and_skips_are_rejected() {
    let mut proposal = entry("MAC", "mac", 1);
    proposal["body"]["scope"] = json!({"computers":["mac"]});
    let mut overflow = entry("OVERFLOW", "a", 2);
    overflow["parent"]["counter"] = json!(u64::MAX);
    let mut skip = entry("SKIP", "a", 2);
    skip["version"]["counter"] = json!(9);
    let merged = ok(&merge(
        "a",
        json!([
            sent("mac", &[proposal.clone(), entry("WIDE", "mac", 1)]),
            sent("a", &[overflow, skip, entry("SPOOF", "b", 1)]),
            sent("vm", &[entry("VM", "vm", 1)]),
            sent("gone", &[entry("OLD", "gone", 1)])
        ]),
    ));
    assert_eq!(merged["applied"], 0);
    assert_eq!(merged["proposals"].as_array().unwrap().len(), 1);
    assert_eq!(merged["proposals"][0]["reason"], "from_desktop");
    assert_eq!(merged["rejected"].as_array().unwrap().len(), 6);
    assert!(
        merged["replica_state"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    proposal["version"]["member"] = json!("a");
    let scoped = sent("a", &[proposal]);
    assert_eq!(
        ok(&merge("vm", json!([scoped])))["rejected"][0]["entry_id"],
        "MAC"
    );
    assert_eq!(ok(&merge("mac", json!([scoped])))["applied"], 1);
}

#[test]
fn tombstone_expiry_forgets_the_whole_tree_and_revocation_drops_plaintext() {
    let root = entry("TOKEN", "a", 1);
    let mut tomb = entry("TOKEN", "a", 2);
    tomb["body"] = json!({"kind":"tombstone","at":100});
    let mut request = merge("a", json!([sent("a", &[root.clone(), tomb])]));
    request["now_secs"] = json!(100 + TOMBSTONE_TTL_SECS);
    let kept = ok(&request);
    assert_eq!(kept["replica_state"]["winners"]["TOKEN"]["counter"], 2);
    request["updates"] = json!([]);
    request["replica_state"] = kept["replica_state"].clone();
    request["now_secs"] = json!(101 + TOMBSTONE_TTL_SECS);
    let expired = ok(&request);
    assert!(
        expired["replica_state"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let mut request = merge("mac", json!([sent("a", &[root])]));
    request["replica_state"] = ok(&request)["replica_state"].clone();
    let old = request["updates"].clone();
    request["updates"] = json!([{"sender_member_id":"a","payload":{"revocations":[
        {"entry_id":"TOKEN","version":{"member":"a","counter":2},"at":100}
    ]}}]);
    let revoked = ok(&request);
    assert!(!revoked.to_string().contains("private-test-value"));
    request["replica_state"] = revoked["replica_state"].clone();
    request["updates"] = old;
    assert!(ok(&request)["replica_state"] == revoked["replica_state"]);
}

fn delivery(key: &SigningKey, dest: &str, state: &str) -> Value {
    let mut record = json!({"entry_id":"TOKEN","computer":"mac","target":"computer",
        "dest":dest,"generation":5,"state":state,"at":100});
    let typed: DeliveryRecord = serde_json::from_value(record.clone()).unwrap();
    record["receipt"] = json!(STANDARD.encode(raw_signature(key, &typed.signed_payload())));
    record
}

#[test]
fn delivery_locations_merge_only_with_matching_computer_receipts() {
    let key = signing_key(42);
    let records = [
        delivery(&key, "env", "written"),
        delivery(&key, "env", "removed"),
        delivery(&key, "keychain:demo", "written"),
        delivery(&signing_key(43), "forged", "written"),
    ];
    let mut request = merge(
        "b",
        json!([{"sender_member_id":"a","payload":{"deliveries":records}}]),
    );
    request["members"][2]["device_key_b64"] = json!(STANDARD.encode(compressed(&key)));
    let merged = ok(&request);
    assert_eq!(merged["rejected"].as_array().unwrap().len(), 1);
    let state = &merged["replica_state"];
    assert_eq!(state["deliveries"].as_array().unwrap().len(), 2);
    assert_eq!(state["deliveries"][0]["state"], "removed");
    request["updates"][0]["payload"]["deliveries"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert!(ok(&request)["replica_state"] == *state);
    request["replica_state"] = state.clone();
    assert_eq!(ok(&request)["applied"], 0);
    request["members"].as_array_mut().unwrap().remove(2);
    let removed = ok(&request);
    assert!(removed["replica_state"] == *state);
    assert_eq!(removed["rejected"].as_array().unwrap().len(), records.len());
}

#[test]
fn an_equivocating_orphan_cannot_break_the_next_replay() {
    let child = entry("TOKEN", "a", 2);
    let mut forged = child.clone();
    forged["body"]["value"] = json!("conflicting");
    let mut request = merge("a", json!([sent("a", &[child, forged])]));
    let waiting = ok(&request);
    assert_eq!(waiting["rejected"].as_array().unwrap().len(), 1);
    request["replica_state"] = waiting["replica_state"].clone();
    request["updates"] = json!([sent("a", &[entry("TOKEN", "a", 1)])]);
    request["replica_state"] = ok(&request)["replica_state"].clone();
    request["updates"] = json!([]);
    assert_eq!(
        ok(&request)["replica_state"]["winners"]["TOKEN"]["counter"],
        2
    );
}

#[test]
fn an_accepted_name_reuse_replays_without_approving_new_conflicts() {
    let mut renamed = entry("A", "a", 2);
    renamed["body"]["name"] = json!("NEW");
    let mut reused = entry("B", "a", 1);
    reused["body"]["name"] = json!("A");
    let mut request = merge("a", json!([sent("a", &[entry("A", "a", 1), renamed])]));
    request["replica_state"] = ok(&request)["replica_state"].clone();
    request["updates"] = json!([sent("a", &[reused])]);
    request["replica_state"] = ok(&request)["replica_state"].clone();
    let mut conflict = entry("C", "a", 1);
    conflict["body"]["name"] = json!("A");
    request["updates"] = json!([sent("a", &[conflict])]);
    let replayed = ok(&request);
    assert_eq!(replayed["proposals"][0]["reason"], "name_conflict");
    assert_eq!(
        replayed["replica_state"]["winners"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
}
