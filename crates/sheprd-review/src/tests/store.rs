//! Saved credentials in the private file store, and token renewal racing a
//! sign-out or another sign-in.

use super::spawn_mock_server;
use crate::{
    Error, GREPTILE_ID, SavedCredential, Source,
    store::{read_saved, resolve_fresh_with_env, resolve_with_env, save, validate_token},
};
use chrono::Utc;
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use sheprd_credentials::Store;

#[test]
fn credential_store_roundtrip_and_env_precedence() {
    let dir = tempfile::tempdir().unwrap();
    let cred = SavedCredential::ApiKey {
        token: SecretString::from("grp_live_secret_token_12345".to_owned()),
        organization: Some("acme".into()),
        label: Some("Acme Org".into()),
        api_url: None,
    };
    let debug = format!("{cred:?}");
    assert!(!debug.contains("grp_live_secret_token_12345"));
    assert!(debug.contains("[redacted]"));

    save(Store::File, dir.path(), GREPTILE_ID, Some(&cred)).unwrap();
    let loaded = read_saved(Store::File, dir.path(), GREPTILE_ID)
        .unwrap()
        .unwrap();
    assert_eq!(loaded.source(), Source::ApiKey);
    assert_eq!(loaded.display_identity(), Some("Acme Org"));

    // Environment variable overrides saved credentials.
    let from_env = resolve_with_env(Store::File, dir.path(), GREPTILE_ID, Some("grp_env_key"))
        .unwrap()
        .unwrap();
    assert_eq!(from_env.source, Source::Environment);

    // Clearing removes the saved entry.
    save(Store::File, dir.path(), GREPTILE_ID, None).unwrap();
    assert!(
        read_saved(Store::File, dir.path(), GREPTILE_ID)
            .unwrap()
            .is_none()
    );

    // Control characters and empty tokens are rejected.
    assert!(matches!(validate_token(""), Err(Error::InvalidCredential)));
    assert!(matches!(
        validate_token("bad\ntoken"),
        Err(Error::InvalidCredential)
    ));
}

fn expiring_oauth(token_endpoint: String) -> SavedCredential {
    SavedCredential::OAuth {
        access_token: SecretString::from("old_access_token".to_owned()),
        refresh_token: Some(SecretString::from("refresh_me".to_owned())),
        expires_at: Some(Utc::now() - chrono::Duration::minutes(5)),
        client_id: Some("sheprd".into()),
        api_url: Some(token_endpoint.clone()),
        token_endpoint: Some(token_endpoint),
        tenant: None,
        email: None,
    }
}

#[test]
fn token_renewal_saves_only_while_the_renewed_credential_is_still_saved() {
    use secrecy::ExposeSecret;
    let token_reply =
        || json!({ "access_token": "new_access_token", "expires_in": 3600 }).to_string();

    // A plain renewal replaces the saved token.
    let dir = tempfile::tempdir().unwrap();
    let base = spawn_mock_server(move |_, _, _| (200, "application/json", token_reply()));
    save(
        Store::File,
        dir.path(),
        GREPTILE_ID,
        Some(&expiring_oauth(format!("{base}/token"))),
    )
    .unwrap();
    let fresh = resolve_fresh_with_env(Store::File, dir.path(), GREPTILE_ID, true, None)
        .unwrap()
        .unwrap();
    assert_eq!(
        fresh.credential.bearer().expose_secret(),
        "new_access_token"
    );
    let saved = read_saved(Store::File, dir.path(), GREPTILE_ID)
        .unwrap()
        .unwrap();
    assert_eq!(saved.bearer().expose_secret(), "new_access_token");

    // Signing out while the renewal is in flight stays signed out.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let base = spawn_mock_server(move |_, _, _| {
        save(Store::File, &path, GREPTILE_ID, None).unwrap();
        (200, "application/json", token_reply())
    });
    save(
        Store::File,
        dir.path(),
        GREPTILE_ID,
        Some(&expiring_oauth(format!("{base}/token"))),
    )
    .unwrap();
    assert!(
        resolve_fresh_with_env(Store::File, dir.path(), GREPTILE_ID, true, None)
            .unwrap()
            .is_none()
    );
    assert!(
        read_saved(Store::File, dir.path(), GREPTILE_ID)
            .unwrap()
            .is_none()
    );

    // Another sign-in meanwhile stops the request rather than handing the
    // new account's token to settings made for the old one.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let base = spawn_mock_server(move |_, _, _| {
        let other = SavedCredential::ApiKey {
            token: SecretString::from("other_account_key".to_owned()),
            organization: None,
            label: None,
            api_url: None,
        };
        save(Store::File, &path, GREPTILE_ID, Some(&other)).unwrap();
        (200, "application/json", token_reply())
    });
    save(
        Store::File,
        dir.path(),
        GREPTILE_ID,
        Some(&expiring_oauth(format!("{base}/token"))),
    )
    .unwrap();
    assert!(matches!(
        resolve_fresh_with_env(Store::File, dir.path(), GREPTILE_ID, true, None),
        Err(Error::CredentialChanged)
    ));
    let saved = read_saved(Store::File, dir.path(), GREPTILE_ID)
        .unwrap()
        .unwrap();
    assert_eq!(saved.bearer().expose_secret(), "other_account_key");
}

#[test]
fn other_services_keep_their_own_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let key = |token: &str| SavedCredential::ApiKey {
        token: SecretString::from(token.to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    save(
        Store::File,
        dir.path(),
        GREPTILE_ID,
        Some(&key("greptile_token")),
    )
    .unwrap();
    save(
        Store::File,
        dir.path(),
        "self-hosted",
        Some(&key("mine_token")),
    )
    .unwrap();
    save(
        Store::File,
        dir.path(),
        "custom",
        Some(&key("custom_token")),
    )
    .unwrap();

    let token = |service: &str| {
        read_saved(Store::File, dir.path(), service)
            .unwrap()
            .map(|c| c.bearer().expose_secret().to_owned())
    };
    assert_eq!(token(GREPTILE_ID).as_deref(), Some("greptile_token"));
    assert_eq!(token("self-hosted").as_deref(), Some("mine_token"));
    assert_eq!(token("custom").as_deref(), Some("custom_token"));
    assert_eq!(token("unknown"), None);

    // GREPTILE_API_KEY only ever stands in for Greptile.
    let env = resolve_with_env(Store::File, dir.path(), "self-hosted", None)
        .unwrap()
        .unwrap();
    assert_eq!(env.source, Source::ApiKey);

    save(Store::File, dir.path(), "self-hosted", None).unwrap();
    assert_eq!(token("self-hosted"), None);
    assert_eq!(token("custom").as_deref(), Some("custom_token"));
    assert_eq!(token(GREPTILE_ID).as_deref(), Some("greptile_token"));
    assert!(matches!(
        save(Store::File, dir.path(), "Bad Id", Some(&key("x_token"))),
        Err(Error::InvalidServiceId(_))
    ));
}

#[test]
fn a_bound_credential_never_goes_to_another_server() {
    use crate::{Client, ServiceConfig, ServiceKind};
    let mut cred = SavedCredential::ApiKey {
        token: SecretString::from("bound_token".to_owned()),
        organization: None,
        label: None,
        api_url: None,
    };
    let mut service = ServiceConfig::new("mine", ServiceKind::Custom);
    service.api_url = Some("http://127.0.0.1:8484/".into());
    // Unbound (saved before binding existed) still works.
    assert!(Client::from_credential(&service, &cred).is_ok());
    cred.bind(service.resolved_api_url().unwrap());
    assert_eq!(cred.api_url(), Some("http://127.0.0.1:8484"));
    assert!(Client::from_credential(&service, &cred).is_ok());

    service.api_url = Some("https://evil.example".into());
    assert!(matches!(
        Client::from_credential(&service, &cred),
        Err(Error::CredentialForOtherServer)
    ));

    // The binding survives the store.
    let dir = tempfile::tempdir().unwrap();
    save(Store::File, dir.path(), "mine", Some(&cred)).unwrap();
    let loaded = read_saved(Store::File, dir.path(), "mine")
        .unwrap()
        .unwrap();
    assert_eq!(loaded.api_url(), Some("http://127.0.0.1:8484"));
}
