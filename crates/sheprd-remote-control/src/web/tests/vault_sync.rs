//! A member posts sealed vault updates; the recipient pulls and
//! acknowledges them through the paired, signed-in API.

use super::*;
use crate::{
    auth::devices::RelayKeys,
    control::fleet::{Bundle, Log, MemberId, sync::text},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

fn fleet_state(dir: &std::path::Path) -> (Shared, [Bundle; 3]) {
    let mut state = state(dir);
    let fleet = crate::fleet::Fleet::load(dir, now_ms()).unwrap();
    let (log, phones) = Log::vault_test_fleet();
    fleet.inner().log = Some(log);
    Arc::get_mut(&mut state).unwrap().fleet = Some(Arc::new(fleet));
    (state, phones)
}

fn paired(state: &Shared, seed: u8, bundle: &Bundle) -> String {
    let (device, token) = signed_in(state, seed);
    let keys = RelayKeys {
        dial: text(&bundle.dial),
        tunnel: text(&bundle.tunnel),
    };
    assert!(
        state
            .auth()
            .devices_mut()
            .set_relay(&device, keys, now_ms())
            .unwrap()
    );
    token
}

fn envelope(sender: MemberId, recipient: MemberId, seq: u64) -> Value {
    json!({
        "id": format!("env-{seq}"),
        "sender_member_id": sender.to_string(),
        "recipient_member_id": recipient.to_string(),
        "seq": seq,
        "created_secs": 1_800_000_000u64,
        "kind": "entry",
        "ciphertext_b64": STANDARD.encode([seq as u8; 48]),
    })
}

fn authorized(mut request: HttpRequest<Body>, token: &str) -> HttpRequest<Body> {
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    request
}

#[tokio::test]
async fn sync_routes_push_pull_and_ack() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [a, b, _]) = fleet_state(dir.path());
    let sender = paired(&state, 6, &a);
    let token = paired(&state, 7, &b);
    let envelope = |seq| envelope(a.id(), b.id(), seq);
    let push = json!({ "envelopes": [envelope(1), envelope(2), envelope(1)] });
    let (status, _, body) = send(
        &state,
        authorized(post("/api/v2/vault/sync", push), &sender),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["accepted"], 2);
    assert_eq!(reply["duplicate"], 1);
    assert_eq!(reply["dropped_unknown_recipient"], 0);

    let pull = json!({ "recipient": b.id().to_string(), "after_seq": { a.id().to_string(): 1 } });
    let (status, _, body) = send(
        &state,
        authorized(post("/api/v2/vault/sync/pull", pull), &token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(reply["resync_required"], false);
    assert_eq!(reply["envelopes"].as_array().unwrap().len(), 1);
    assert_eq!(reply["envelopes"][0], envelope(2));

    let ack = json!({ "recipient": b.id().to_string(), "through_seq": { a.id().to_string(): 2 } });
    let (status, _, body) = send(
        &state,
        authorized(post("/api/v2/vault/sync/ack", ack), &token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["freed"], 2);

    let pull = json!({ "recipient": b.id().to_string() });
    let (_, _, body) = send(
        &state,
        authorized(post("/api/v2/vault/sync/pull", pull), &token),
    )
    .await;
    let reply: Value = serde_json::from_str(&body).unwrap();
    assert!(reply["envelopes"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn sync_routes_need_a_session_and_a_well_formed_body() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [a, b, _]) = fleet_state(dir.path());
    let envelope = |seq| envelope(a.id(), b.id(), seq);
    let push = json!({ "envelopes": [envelope(1)] });
    let (status, _, _) = send(&state, post("/api/v2/vault/sync", push)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let token = paired(&state, 7, &a);
    for (path, body) in [
        ("/api/v2/vault/sync", json!({ "envelopes": [] })),
        ("/api/v2/vault/sync", json!({ "envelopes": [{ "seq": 1 }] })),
        ("/api/v2/vault/sync/pull", json!({ "recipient": "nope" })),
        (
            "/api/v2/vault/sync/ack",
            json!({ "recipient": a.id().to_string(), "through_seq": { "nope": 1 } }),
        ),
    ] {
        let (status, _, reply) = send(&state, authorized(post(path, body), &token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {reply}");
    }
    let mut bad = envelope(1);
    bad["seq"] = json!(0);
    let (status, _, reply) = send(
        &state,
        authorized(
            post("/api/v2/vault/sync", json!({ "envelopes": [bad] })),
            &token,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{reply}");
    // Refusals never echo the sealed bytes.
    assert!(!reply.contains(envelope(1)["ciphertext_b64"].as_str().unwrap()));
}

#[tokio::test]
async fn a_forged_sender_rejects_the_entire_batch_before_it_can_claim_sequence_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [a, b, _]) = fleet_state(dir.path());
    let first = paired(&state, 6, &a);
    let second = paired(&state, 7, &b);
    let push = |envelopes: Value| post("/api/v2/vault/sync", json!({ "envelopes": envelopes }));
    let outgoing = envelope(a.id(), b.id(), 1);
    let incoming = envelope(b.id(), a.id(), 1);
    let mixed = push(json!([outgoing, incoming]));
    assert_eq!(
        send(&state, authorized(mixed, &first)).await.0,
        StatusCode::FORBIDDEN
    );
    for (token, valid) in [(first, outgoing), (second, incoming)] {
        let (status, _, body) = send(&state, authorized(push(json!([valid])), &token)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["accepted"], 1);
    }
}

#[tokio::test]
async fn another_phone_cannot_read_or_acknowledge_a_mailbox() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [a, b, _]) = fleet_state(dir.path());
    let sender = paired(&state, 6, &a);
    let recipient = paired(&state, 7, &b);
    let sent = json!([envelope(a.id(), b.id(), 1), envelope(a.id(), b.id(), 2)]);
    let push = post("/api/v2/vault/sync", json!({ "envelopes": sent }));
    assert_eq!(
        send(&state, authorized(push, &sender)).await.0,
        StatusCode::OK
    );
    let pull = || {
        post(
            "/api/v2/vault/sync/pull",
            json!({ "recipient": b.id().to_string() }),
        )
    };
    let ack = post(
        "/api/v2/vault/sync/ack",
        json!({
            "recipient": b.id().to_string(), "through_seq": { a.id().to_string(): 2 }
        }),
    );
    for request in [pull(), ack] {
        assert_eq!(
            send(&state, authorized(request, &sender)).await.0,
            StatusCode::FORBIDDEN
        );
    }
    let (status, _, body) = send(&state, authorized(pull(), &recipient)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["envelopes"],
        sent
    );
}

async fn assert_unmapped(state: &Shared, token: &str, id: MemberId) {
    for (path, body) in [
        (
            "/api/v2/vault/sync",
            json!({ "envelopes": [envelope(id, MemberId([9; 32]), 1)] }),
        ),
        (
            "/api/v2/vault/sync/pull",
            json!({ "recipient": id.to_string() }),
        ),
        (
            "/api/v2/vault/sync/ack",
            json!({ "recipient": id.to_string(), "through_seq": {} }),
        ),
        ("/api/v2/vault/lease", json!({ "entry_id": "gh-1" })),
        (
            "/api/v2/vault/lease",
            json!({ "entry_id": "gh-1", "member": id.to_string() }),
        ),
    ] {
        let (status, _, reply) = send(state, authorized(post(path, body), token)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {reply}");
    }
}

#[tokio::test]
async fn a_mailbox_and_a_lease_require_both_keys_of_one_live_member() {
    let dir = tempfile::tempdir().unwrap();
    let (state, [a, b, removed]) = fleet_state(dir.path());
    let (_, missing) = signed_in(&state, 5);
    assert_unmapped(&state, &missing, a.id()).await;
    let mixed = Bundle {
        tunnel: b.tunnel,
        ..a.clone()
    };
    let mixed = paired(&state, 6, &mixed);
    assert_unmapped(&state, &mixed, a.id()).await;
    assert_unmapped(&state, &mixed, b.id()).await;
    let former = paired(&state, 7, &removed);
    assert_unmapped(&state, &former, removed.id()).await;
    assert_unmapped(&state, &former, a.id()).await;
}

#[tokio::test]
async fn a_mailbox_and_a_lease_require_an_active_fleet() {
    let dir = tempfile::tempdir().unwrap();
    let (mut state, [a, _, _]) = fleet_state(dir.path());
    let token = paired(&state, 6, &a);
    state.fleet.as_ref().unwrap().inner().log = None;
    assert_unmapped(&state, &token, a.id()).await;
    Arc::get_mut(&mut state).unwrap().fleet = None;
    assert_unmapped(&state, &token, a.id()).await;
}

mod lease {
    use super::*;
    use crate::vault_sync::{
        LeaseBroker, Members,
        lease::{Fresh, LeaseError, MAX_LEASE_SECS, RefreshError, Refresher, token_id},
    };
    use secrecy::SecretString;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// Owns `gh-1`; each refresh hands out `token-N`, valid for two hours.
    #[derive(Default)]
    struct Owner {
        refreshes: AtomicUsize,
        fail: bool,
        borrower: Option<MemberId>,
    }

    impl Refresher for Owner {
        fn owns(&self, entry_id: &str) -> bool {
            entry_id == "gh-1"
        }

        fn may_lend(&self, _: &str, requester: &MemberId) -> bool {
            self.borrower.is_none_or(|id| id == *requester)
        }

        fn refresh(&self, _entry_id: &str) -> Result<Fresh, RefreshError> {
            // Long enough for racing requests to queue behind this one.
            std::thread::sleep(std::time::Duration::from_millis(20));
            if self.fail {
                return Err(RefreshError::Failed);
            }
            let n = self.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(Fresh {
                access_token: SecretString::from(format!("token-{n}")),
                expires_at_secs: now() + 2 * MAX_LEASE_SECS,
            })
        }
    }

    fn owner(state: &Shared) -> Arc<Owner> {
        let owner = Arc::new(Owner::default());
        state
            .vault_sync
            .lease()
            .set_refresher(Some(owner.clone() as Arc<dyn Refresher>));
        owner
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn hex(bytes: &[u8; 32]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    async fn ask(state: &Shared, token: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, body) =
            send(state, authorized(post("/api/v2/vault/lease", body), token)).await;
        (status, serde_json::from_str(&body).unwrap())
    }

    #[tokio::test]
    async fn naming_another_member_cannot_borrow_their_scoped_lease() {
        let dir = tempfile::tempdir().unwrap();
        let (state, [a, b, _]) = fleet_state(dir.path());
        let first = paired(&state, 6, &a);
        let second = paired(&state, 7, &b);
        state.vault_sync.lease().set_refresher(Some(Arc::new(Owner {
            borrower: Some(b.id()),
            ..Owner::default()
        })));
        let scoped = json!({ "entry_id": "gh-1", "member": b.id().to_string() });
        assert_eq!(ask(&state, &second, scoped.clone()).await.0, StatusCode::OK);
        for body in [scoped, json!({ "entry_id": "gh-1" })] {
            assert_eq!(ask(&state, &first, body).await.0, StatusCode::FORBIDDEN);
        }
    }

    #[tokio::test]
    async fn a_member_borrows_a_capped_grant_and_reuses_it() {
        let dir = tempfile::tempdir().unwrap();
        let (state, [phone, _, _]) = fleet_state(dir.path());
        let owner = owner(&state);
        let token = paired(&state, 7, &phone);
        let before = now();
        let (status, grant) = ask(&state, &token, json!({ "entry_id": "gh-1" })).await;
        assert_eq!(status, StatusCode::OK, "{grant}");
        assert_eq!(grant["access_token"], "token-1");
        let expected = token_id(&SecretString::from("token-1".to_owned()));
        assert_eq!(grant["token_id"], hex(&expected));
        let expires = grant["expires_at_secs"].as_u64().unwrap();
        assert!(expires > before && expires <= now() + MAX_LEASE_SECS);

        let (status, again) = ask(&state, &token, json!({ "entry_id": "gh-1" })).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again, grant);
        assert_eq!(owner.refreshes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_refused_token_refreshes_once_for_every_peer_that_reports_it() {
        let dir = tempfile::tempdir().unwrap();
        let (state, [phone, _, _]) = fleet_state(dir.path());
        let owner = owner(&state);
        let token = paired(&state, 7, &phone);
        let (_, first) = ask(&state, &token, json!({ "entry_id": "gh-1" })).await;
        let refused = first["token_id"].clone();
        let reports = (0..4).map(|_| {
            let state = state.clone();
            let token = token.clone();
            let refused = refused.clone();
            tokio::spawn(async move {
                ask(
                    &state,
                    &token,
                    json!({ "entry_id": "gh-1", "rejected_token_id": refused }),
                )
                .await
            })
        });
        let mut grants = Vec::new();
        for report in reports.collect::<Vec<_>>() {
            let (status, grant) = report.await.unwrap();
            assert_eq!(status, StatusCode::OK, "{grant}");
            grants.push(grant);
        }
        assert!(
            grants
                .iter()
                .all(|grant| grant["access_token"] == "token-2")
        );
        assert_eq!(owner.refreshes.load(Ordering::SeqCst), 2);
        // An older refused id names a token already replaced.
        let (_, latest) = ask(
            &state,
            &token,
            json!({ "entry_id": "gh-1", "rejected_token_id": refused }),
        )
        .await;
        assert_eq!(latest["access_token"], "token-2");
        assert_eq!(owner.refreshes.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_entry_this_daemon_does_not_own_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let (state, [phone, _, _]) = fleet_state(dir.path());
        let token = paired(&state, 7, &phone);
        // No refresher: nothing is lent.
        let (status, _) = ask(&state, &token, json!({ "entry_id": "gh-1" })).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let owner = owner(&state);
        let (status, reply) = ask(&state, &token, json!({ "entry_id": "other" })).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{reply}");
        assert_eq!(owner.refreshes.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_lease_needs_a_session_and_a_well_formed_request() {
        let dir = tempfile::tempdir().unwrap();
        let (state, [phone, _, _]) = fleet_state(dir.path());
        owner(&state);
        let (status, _, _) = send(
            &state,
            post("/api/v2/vault/lease", json!({ "entry_id": "gh-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let token = paired(&state, 7, &phone);
        for body in [
            json!({ "entry_id": "../x" }),
            json!({ "entry_id": "" }),
            json!({ "entry_id": "gh-1", "rejected_token_id": "zz" }),
            json!({ "entry_id": "gh-1", "member": "nope" }),
            json!({ "nope": 1 }),
        ] {
            let (status, reply) = ask(&state, &token, body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}: {reply}");
        }
    }

    #[test]
    fn a_removed_member_cannot_borrow() {
        let broker = LeaseBroker::default();
        broker.set_refresher(Some(Arc::new(Owner::default())));
        let (kept, removed) = (MemberId([1; 32]), MemberId([2; 32]));
        let members = Members {
            live: [kept].into(),
            recipients: [kept].into(),
        };
        let lease = |requester: Option<&MemberId>| {
            broker.lease("gh-1", None, requester, Some(&members), 1_000)
        };
        assert_eq!(lease(Some(&removed)).unwrap_err(), LeaseError::Forbidden);
        assert_eq!(lease(None).unwrap_err(), LeaseError::Forbidden);
        for requester in [None, Some(&kept)] {
            assert_eq!(
                broker
                    .lease("gh-1", None, requester, None, 1_000)
                    .unwrap_err(),
                LeaseError::Forbidden
            );
        }
        let grant = lease(Some(&kept)).unwrap();
        assert_eq!(grant.access_token.expose_secret(), "token-1");
        assert_eq!(grant.expires_at_secs, 1_000 + MAX_LEASE_SECS);
    }

    #[test]
    fn racing_threads_share_one_refresh_and_a_failure_caches_nothing() {
        let broker = Arc::new(LeaseBroker::default());
        let owner = Arc::new(Owner::default());
        broker.set_refresher(Some(owner.clone()));
        let id = MemberId([1; 32]);
        let members = Members {
            live: [id].into(),
            ..Members::default()
        };
        let first = broker
            .lease("gh-1", None, Some(&id), Some(&members), 1_000)
            .unwrap();
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let broker = Arc::clone(&broker);
                let members = members.clone();
                let refused = first.token_id;
                std::thread::spawn(move || {
                    broker
                        .lease("gh-1", Some(refused), Some(&id), Some(&members), 1_000)
                        .unwrap()
                })
            })
            .collect();
        for thread in threads {
            let grant = thread.join().unwrap();
            assert_eq!(grant.access_token.expose_secret(), "token-2");
            assert!(!format!("{grant:?}").contains("token-2"));
        }
        assert_eq!(owner.refreshes.load(Ordering::SeqCst), 2);

        // A grant near its end is renewed.
        let late = 1_000 + MAX_LEASE_SECS - 30;
        let renewed = broker
            .lease("gh-1", None, Some(&id), Some(&members), late)
            .unwrap();
        assert_eq!(renewed.access_token.expose_secret(), "token-3");

        let failing = LeaseBroker::default();
        failing.set_refresher(Some(Arc::new(Owner {
            fail: true,
            ..Owner::default()
        })));
        assert_eq!(
            failing
                .lease("gh-1", None, Some(&id), Some(&members), 1_000)
                .unwrap_err(),
            LeaseError::Refresh
        );
    }
}
