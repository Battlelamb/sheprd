//! The loopback callback: a sign-in the browser answers twice still finishes,
//! and one that only fails stops shortly after with the server's reason.

use super::spawn_mock_server;
use crate::{Error, SavedCredential, oauth};
use secrecy::ExposeSecret;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

/// A browser's view of a started sign-in: where to return and with what state.
struct Browser {
    redirect_uri: String,
    state: String,
}

impl Browser {
    /// Sends one browser request to the loopback listener with `query` and
    /// this sign-in's state.
    fn visit(&self, query: &str) {
        let url = url::Url::parse(&self.redirect_uri).unwrap();
        let mut stream = TcpStream::connect(("127.0.0.1", url.port().unwrap())).unwrap();
        let request = format!(
            "GET {}?{query}&state={} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            url.path(),
            self.state
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        let _ = stream.read_to_string(&mut reply);
    }
}

/// Starts a sign-in against a mock authorization server that grants a token.
fn start() -> (oauth::PendingOAuth, Browser) {
    let base = Arc::new(Mutex::new(String::new()));
    let own = Arc::clone(&base);
    let url = spawn_mock_server(move |_, path, _| {
        let own = own.lock().unwrap().clone();
        let reply = match path {
            "/.well-known/oauth-protected-resource" => {
                json!({ "resource":own, "authorization_servers": [own], "scopes_supported": ["read"] })
            }
            "/.well-known/oauth-authorization-server" => json!({
                "issuer": own,
                "authorization_endpoint": format!("{own}/auth"),
                "token_endpoint": format!("{own}/token"),
                "registration_endpoint": format!("{own}/register"),
            }),
            "/register" => json!({ "client_id": "client-1" }),
            "/token" => json!({ "access_token": "signed-in", "expires_in": 3600 }),
            _ => return (404, "application/json", "{}".to_owned()),
        };
        (200, "application/json", reply.to_string())
    });
    *base.lock().unwrap() = url.clone();

    let pending = oauth::start(&url, true, None).unwrap();
    let authorize = url::Url::parse(&pending.authorize_url).unwrap();
    let param = |name: &str| {
        authorize
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .unwrap()
    };
    let browser = Browser {
        redirect_uri: param("redirect_uri"),
        state: param("state"),
    };
    (pending, browser)
}

#[test]
fn code_after_an_error_redirect_still_signs_in() {
    let (pending, browser) = start();
    let visits = thread::spawn(move || {
        // As Ory does when its login step runs twice: an error, then the code.
        browser.visit("error=request_forbidden");
        browser.visit("code=the-code");
    });

    let credential = pending.wait_and_exchange(|| false).unwrap();
    visits.join().unwrap();
    let SavedCredential::OAuth { access_token, .. } = credential else {
        panic!("expected an OAuth credential");
    };
    assert_eq!(access_token.expose_secret(), "signed-in");
}

#[test]
fn error_without_a_code_ends_after_the_grace_with_its_reason() {
    let grace = Duration::from_millis(600);
    let (pending, browser) = start();
    let pending = pending.with_error_grace(grace);
    let started = Instant::now();
    let visits = thread::spawn(move || {
        browser.visit("error=request_forbidden&error_description=The+request+is+not+allowed");
        // A second error must neither replace the first nor restart the wait.
        thread::sleep(Duration::from_millis(400));
        browser.visit("error=access_denied");
    });

    let error = pending.wait_and_exchange(|| false).unwrap_err();
    let elapsed = started.elapsed();
    visits.join().unwrap();
    let Error::OAuth(message) = error else {
        panic!("expected the server's error, got {error:?}");
    };
    assert_eq!(message, "request_forbidden: The request is not allowed");
    assert!(elapsed >= grace, "stopped before the grace: {elapsed:?}");
    // A restarted wait would end 400 ms + grace after the first error.
    assert!(
        elapsed < Duration::from_millis(950),
        "the second error restarted the wait: {elapsed:?}"
    );
}

#[test]
fn unrelated_error_callback_cannot_end_a_pending_sign_in() {
    let (pending, browser) = start();
    let pending = pending.with_error_grace(Duration::ZERO);
    let visits = thread::spawn(move || {
        let unrelated = Browser {
            redirect_uri: browser.redirect_uri.clone(),
            state: "different".into(),
        };
        unrelated.visit("error=access_denied");
        browser.visit("code=the-code");
    });
    let credential = pending.wait_and_exchange(|| false).unwrap();
    visits.join().unwrap();
    assert_eq!(credential.bearer().expose_secret(), "signed-in");
}
