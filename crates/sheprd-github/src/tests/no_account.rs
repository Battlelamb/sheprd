//! When it is certain that an account holds no sign-in.
use super::*;

/// An account whose look for a saved sign-in ended with `result`.
fn looked(result: Result<Option<Profile>>) -> Auth {
    let mut auth = Auth::default();
    auth.initialize_with(Store::File);
    assert!(auth.poll_at(Instant::now(), |_| panic!("no write"), |_, _| Ok(None)));
    assert!(!auth.has_no_account(), "still looking");
    auth.complete_profile_fixture(result);
    assert!(auth.poll_at(
        Instant::now(),
        |_| panic!("no write"),
        |_, _| panic!("no second look"),
    ));
    auth
}

#[test]
fn an_account_not_looked_for_yet_is_not_known_to_be_absent() {
    assert!(!Auth::default().has_no_account());
}

#[test]
fn nothing_saved_means_no_account() {
    assert!(looked(Ok(None)).has_no_account());
}

#[test]
fn a_credential_github_refused_means_no_account() {
    assert!(looked(Err(Error::Authentication)).has_no_account());
}

#[test]
fn a_look_that_did_not_reach_github_settles_nothing() {
    assert!(!looked(Err(Error::Status(503))).has_no_account());
}

#[test]
fn signing_out_means_no_account_at_once() {
    let mut connected = Auth::connected_fixture();
    assert!(!connected.has_no_account());
    connected.sign_out();
    assert!(connected.has_no_account());

    let mut unreached = looked(Err(Error::Status(503)));
    unreached.sign_out();
    assert!(unreached.has_no_account());
}

#[test]
fn a_sign_in_that_fails_leaves_no_account() {
    let mut auth = looked(Ok(None));
    deliver(
        &mut auth,
        Ok(Reply::Device(
            device(),
            "fixture-client".into(),
            Instant::now(),
        )),
    );
    assert!(auth.poll());
    auth.flow.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    assert!(auth.poll_with_store(|_| panic!("expired code must not write")));
    assert!(auth.failed);
    assert!(auth.has_no_account());
}
