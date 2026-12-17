//! Listen tokens, one per person or machine, each revoked on its own.

use super::*;
use crate::hub::Access;
use std::net::IpAddr;

const ALICE: &str = "alice's token, long enough";
const BOB: &str = "bob's token, also long enough";

fn file(tokens: &[&str]) -> String {
    let mut text = String::from("# Listen tokens\n\n");
    for (index, token) in tokens.iter().enumerate() {
        text.push_str(&format!("person {index}: {token}\n"));
    }
    text
}

#[test]
fn stale_listen_credentials_do_not_ban_neighbours() {
    let hub = Arc::new(Hub::new(
        Limits {
            listens_per_minute: 120,
            ..Limits::default()
        },
        Access::tokens(ALICE).unwrap(),
    ));
    let address = "203.0.113.12".parse().unwrap();
    for _ in 0..10 {
        let result = crate::broker::listen(
            &hub,
            address,
            BOB.as_bytes(),
            &public(&phone()),
            &[0; 64],
            b"test",
        );
        assert!(matches!(result, Err(Status::Forbidden)));
    }
    assert!(!hub.is_banned(address));
}

#[test]
fn each_token_in_the_file_admits_and_others_do_not() {
    let access = Access::tokens(&file(&[ALICE, BOB])).unwrap();
    assert!(access.requires_token());
    let alice = access.admit(Some(ALICE.as_bytes())).unwrap();
    let bob = access.admit(Some(BOB.as_bytes())).unwrap();
    assert!(alice.is_some() && bob.is_some());
    assert_ne!(alice, bob);
    assert!(access.admit(Some(b"a token nobody holds")).is_none());
    assert!(access.admit(None).is_none());
    // The token alone works too, and `#` inside one is part of it.
    let bare = Access::tokens("a #token with a hash in it\n").unwrap();
    assert!(bare.admit(Some(b"a #token with a hash in it")).is_some());
    // An open relay admits anyone, with no token to revoke.
    assert_eq!(Access::Open.admit(None), Some(None));
}

#[test]
fn a_short_token_or_an_empty_file_refuses_the_whole_file() {
    assert!(Access::tokens(&file(&[ALICE, "short"])).is_err());
    assert!(Access::tokens("# nothing but comments\n").is_err());
    // While running, emptying the file revokes everyone.
    let emptied = Access::tokens(&file(&[ALICE])).unwrap();
    assert_eq!(
        emptied.replace("# no one\n").unwrap(),
        Vec::<[u8; 32]>::new()
    );
    assert!(emptied.admit(Some(ALICE.as_bytes())).is_none());
    assert!(emptied.requires_token());
    let access = Access::tokens(&file(&[ALICE])).unwrap();
    // A bad reload keeps the tokens already loaded.
    assert!(access.replace("short").is_err());
    assert!(access.admit(Some(ALICE.as_bytes())).is_some());
}

#[tokio::test]
async fn revoked_websocket_listener_gets_refused_not_replaced() {
    let (address, hub) = start(&Options {
        listen_token: Some(ALICE.into()),
        ..options(Limits::default())
    })
    .await;
    let (mut listener, _) = listen(address, &signing_key(166), Some(ALICE)).await;
    hub.keep_tokens(&hub.access.replace(BOB).unwrap());
    assert_eq!(close_code(&mut listener).await, Some(socket::code::REFUSED));
}

#[tokio::test]
async fn revoking_one_token_closes_only_its_listeners() {
    let hub = Arc::new(Hub::new(
        Limits::default(),
        Access::tokens(&file(&[ALICE, BOB])).unwrap(),
    ));
    let address: IpAddr = "198.51.100.90".parse().unwrap();
    let alice = hub.access.admit(Some(ALICE.as_bytes())).unwrap();
    let bob = hub.access.admit(Some(BOB.as_bytes())).unwrap();
    let alices_route = RouteId::of(signing_key(160).verifying_key());
    let bobs_route = RouteId::of(signing_key(161).verifying_key());
    let mut alices = hub.register_with(alices_route, address, alice).unwrap();
    let _bobs = hub.register_with(bobs_route, address, bob).unwrap();
    let kept = hub.access.replace(&file(&[BOB])).unwrap();
    hub.keep_tokens(&kept);
    assert!(hub.access.admit(Some(ALICE.as_bytes())).is_none());
    // Alice's listener is told: its channel closes.
    let closed = tokio::time::timeout(Duration::from_secs(1), alices.incoming.recv()).await;
    assert!(matches!(closed, Ok(None)));
    assert_eq!(hub.metrics.read(crate::metrics::Gauge::Listeners), 1);
}

#[tokio::test]
async fn revoking_a_token_ends_the_sessions_its_listener_carries() {
    let hub = Arc::new(Hub::new(
        Limits::default(),
        Access::tokens(&file(&[ALICE, BOB])).unwrap(),
    ));
    let alice = hub.access.admit(Some(ALICE.as_bytes())).unwrap();
    let route = RouteId::of(signing_key(162).verifying_key());
    let address: IpAddr = "198.51.100.91".parse().unwrap();
    let registration = hub.register_with(route, address, alice).unwrap();
    registration.set_dial_keys(&[public(&phone())]);
    let waiting = hub
        .dial(route, public(&phone()), "198.51.100.92".parse().unwrap())
        .unwrap()
        .unwrap();
    let session = hub.open(waiting.slot).unwrap();
    let kept = hub.access.replace(&file(&[BOB])).unwrap();
    hub.keep_tokens(&kept);
    tokio::time::timeout(Duration::from_secs(1), session.revoked())
        .await
        .expect("the session outlived its token");
}

#[tokio::test]
async fn a_token_revoked_after_its_check_cannot_register() {
    let hub = Arc::new(Hub::new(
        Limits::default(),
        Access::tokens(&file(&[ALICE, BOB])).unwrap(),
    ));
    // Checked, then revoked before the listener registers.
    let alice = hub.access.admit(Some(ALICE.as_bytes())).unwrap();
    hub.access.replace(&file(&[BOB])).unwrap();
    let route = RouteId::of(signing_key(163).verifying_key());
    let refused = hub.register_with(route, "198.51.100.93".parse().unwrap(), alice);
    assert_eq!(refused.err(), Some(crate::hub::ListenRefusal::Revoked));
}

#[tokio::test]
async fn emptying_the_file_closes_every_token_listener() {
    let hub = Arc::new(Hub::new(
        Limits::default(),
        Access::tokens(&file(&[ALICE, BOB])).unwrap(),
    ));
    let address: IpAddr = "198.51.100.95".parse().unwrap();
    let alice = hub.access.admit(Some(ALICE.as_bytes())).unwrap();
    let route = RouteId::of(signing_key(164).verifying_key());
    let mut listener = hub.register_with(route, address, alice).unwrap();
    let kept = hub.access.replace("").unwrap();
    hub.keep_tokens(&kept);
    let closed = tokio::time::timeout(Duration::from_secs(1), listener.incoming.recv()).await;
    assert!(matches!(closed, Ok(None)));
    let again = RouteId::of(signing_key(165).verifying_key());
    assert!(hub.access.admit(Some(BOB.as_bytes())).is_none());
    assert!(hub.register_with(again, address, alice).is_err());
}

#[tokio::test]
async fn transient_token_file_errors_keep_listeners() {
    use crate::serve::reload_token_file;
    let directory =
        std::env::temp_dir().join(format!("sheprd-relay-tokens-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("tokens");
    std::fs::write(&path, file(&[ALICE])).unwrap();
    let hub = Arc::new(Hub::new(
        Limits::default(),
        Access::tokens(&file(&[ALICE])).unwrap(),
    ));
    let mut last = None;
    reload_token_file(&hub, &path, &mut last);
    let address: IpAddr = "198.51.100.96".parse().unwrap();
    let alice = hub.access.admit(Some(ALICE.as_bytes())).unwrap();
    let route = RouteId::of(signing_key(166).verifying_key());
    let mut listener = hub.register_with(route, address, alice).unwrap();

    std::fs::remove_file(&path).unwrap();
    reload_token_file(&hub, &path, &mut last);
    std::fs::write(&path, "").unwrap();
    reload_token_file(&hub, &path, &mut last);
    assert!(!listener.incoming.is_closed());
    assert!(hub.access.admit(Some(ALICE.as_bytes())).is_some());

    // Back: its tokens work again.
    std::fs::write(&path, file(&[BOB])).unwrap();
    reload_token_file(&hub, &path, &mut last);
    assert!(listener.incoming.recv().await.is_none());
    assert!(matches!(
        listener.removed.try_recv(),
        Ok(crate::hub::Removal::Revoked)
    ));
    let bob = hub.access.admit(Some(BOB.as_bytes())).unwrap();
    assert!(hub.register_with(route, address, bob).is_ok());
    assert!(hub.access.admit(Some(ALICE.as_bytes())).is_none());
    std::fs::remove_dir_all(&directory).unwrap();
}
