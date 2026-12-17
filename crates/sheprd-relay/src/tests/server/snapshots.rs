use super::*;
use crate::limits::{DEFAULT_PRIVATE_STATIC_SHARE_DURATION, DEFAULT_PUBLIC_STATIC_SHARE_DURATION};
#[cfg(feature = "client")]
use crate::{client, serve::bind_quic, wire::static_delete_hash};
use axum::{body::Body, extract::connect_info::MockConnectInfo, http::Request};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn get(
    app: axum::Router,
    path: &str,
    site: &'static str,
) -> (
    axum::http::StatusCode,
    axum::http::HeaderMap,
    axum::body::Bytes,
) {
    let request = Request::get(path)
        .header("sec-fetch-site", site)
        .body(Body::empty())
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, body)
}

#[tokio::test]
async fn default_max_duration_is_1h_public_and_24h_private_and_configurable() {
    let quic = crate::endpoint::QuicInfo {
        pin: crate::endpoint::encode_pin(&[0; 32]),
        port: 8443,
    };

    // Public relay (no listen token): 1h default.
    let public = Options {
        share_viewer: true,
        public_host: Some("public.example".into()),
        ..Options::default()
    };
    let (router, _) = app(&public, Some(quic.clone())).unwrap();
    let router = router.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let (_, _, body) = get(router, "/v1/info", "none").await;
    let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        info.static_share_max_secs,
        Some(DEFAULT_PUBLIC_STATIC_SHARE_DURATION.as_secs() as u32)
    );

    // Private relay (listen token set): 24h default.
    let private = Options {
        share_viewer: true,
        public_host: Some("private.example".into()),
        listen_token: Some(SecretString::from("a-strong-private-listen-token")),
        ..Options::default()
    };
    let (router, _) = app(&private, Some(quic.clone())).unwrap();
    let router = router.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let (_, _, body) = get(router, "/v1/info", "none").await;
    let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        info.static_share_max_secs,
        Some(DEFAULT_PRIVATE_STATIC_SHARE_DURATION.as_secs() as u32)
    );

    // Operator override via CLI/env: 30m and off.
    let custom = Options::parse(
        [
            "--share-viewer".into(),
            "on".into(),
            "--public-host".into(),
            "custom.example".into(),
            "--max-static-share-duration".into(),
            "30m".into(),
        ],
        |_| None,
    )
    .unwrap()
    .unwrap();
    let (router, _) = app(&custom, Some(quic.clone())).unwrap();
    let router = router.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let (_, _, body) = get(router, "/v1/info", "none").await;
    let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
    assert_eq!(info.static_share_max_secs, Some(1800));

    let off = Options::parse(
        [
            "--share-viewer".into(),
            "on".into(),
            "--public-host".into(),
            "off.example".into(),
            "--max-static-share-duration".into(),
            "off".into(),
        ],
        |_| None,
    )
    .unwrap()
    .unwrap();
    let (router, _) = app(&off, Some(quic)).unwrap();
    let router = router.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let (_, _, body) = get(router, "/v1/info", "none").await;
    let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
    assert_eq!(info.static_share_max_secs, None);

    // Over ceiling (> 7d) or 0s is rejected.
    assert!(
        Options::parse(["--max-static-share-duration".into(), "8d".into()], |_| {
            None
        })
        .is_err()
    );
    assert!(
        Options::parse(["--max-static-share-duration".into(), "0s".into()], |_| {
            None
        })
        .is_err()
    );
}

#[cfg(feature = "client")]
#[tokio::test]
async fn static_snapshot_survives_disconnect_enforces_limits_and_deletes_with_token() {
    let (endpoint, quic_info) = bind_quic("127.0.0.1:0".parse().unwrap(), None, None).unwrap();
    let quic_addr = endpoint.local_addr().unwrap();
    let pin = crate::endpoint::decode_pin(&quic_info.pin).unwrap();
    let mut options = Options {
        share_viewer: true,
        public_host: Some("relay.example".into()),
        listen_token: Some(SecretString::from("private-relay-listen-token-1234")),
        max_static_share_duration: Some(Some(Duration::from_secs(300))),
        ..Options::default()
    };
    options.limits.auto_ban = false;
    let (router, hub) = app(&options, Some(quic_info)).unwrap();
    let router = router.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let quic_task = tokio::spawn(crate::quic::run(endpoint, Arc::clone(&hub)));

    let conn = client::connect(quic_addr, pin).await.unwrap();
    let id = [0x11; 16];
    let card_id = [0x22; 16];
    let delete_token = [0x33; 32];
    let delete_hash = static_delete_hash(&delete_token);
    let token = b"private-relay-listen-token-1234";
    let png = b"\x89PNG\r\n\x1a\nfake-card-body";

    // Missing listen token on private relay is refused before reading body.
    assert!(matches!(
        client::publish_static(&conn, b"", id, 60, delete_hash, b"sealed", None).await,
        Err(client::Error::Refused(Status::Forbidden))
    ));

    // Requesting longer than relay max (300s) is refused.
    assert!(matches!(
        client::publish_static(&conn, token, id, 301, delete_hash, b"sealed", None).await,
        Err(client::Error::Refused(Status::Refused))
    ));

    // Non-PNG card bytes are rejected.
    assert!(matches!(
        client::publish_static(
            &conn,
            token,
            id,
            60,
            delete_hash,
            b"sealed",
            Some((card_id, b"not-a-png")),
        )
        .await,
        Err(client::Error::Refused(Status::Malformed))
    ));

    // Valid publish with less than max duration (60s < 300s) and valid PNG card.
    client::publish_static(
        &conn,
        token,
        id,
        60,
        delete_hash,
        b"encrypted-snapshot-bytes",
        Some((card_id, png)),
    )
    .await
    .unwrap();

    // Duplicate id cannot overwrite an existing snapshot.
    assert!(matches!(
        client::publish_static(&conn, token, id, 60, delete_hash, b"overwrite", None).await,
        Err(client::Error::Refused(Status::TooMany))
    ));

    // Disconnect the publisher completely: snapshot and card stay available!
    conn.close(0u32.into(), b"done");
    drop(conn);
    tokio::time::sleep(Duration::from_millis(20)).await;

    let snap_path = format!("/v1/snapshot/{}", URL_SAFE_NO_PAD.encode(id));
    let card_path = format!("/v1/card/{}", URL_SAFE_NO_PAD.encode(card_id));
    let share_card_path = format!("/share/{}", URL_SAFE_NO_PAD.encode(card_id));

    let (status, headers, body) = get(router.clone(), &snap_path, "same-origin").await;
    assert_eq!(status, 200);
    assert_eq!(&body[..], b"encrypted-snapshot-bytes");
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(headers["content-type"], "application/octet-stream");
    assert_eq!(headers["content-security-policy"], "default-src 'none'");
    // Cross-site fetch is refused.
    assert_eq!(get(router.clone(), &snap_path, "cross-site").await.0, 403);

    // Card and card landing page stay available after publisher disconnects.
    let (status, _, body) = get(router.clone(), &card_path, "cross-site").await;
    assert_eq!(status, 200);
    assert_eq!(&body[..], png);
    let (status, _, body) = get(router.clone(), &share_card_path, "cross-site").await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&body).contains("summary_large_image"));

    // Wrong delete token is refused and keeps snapshot intact.
    let conn2 = client::connect(quic_addr, pin).await.unwrap();
    assert!(matches!(
        client::delete_static(&conn2, token, id, &[0x99; 32]).await,
        Err(client::Error::Refused(Status::Refused))
    ));
    assert_eq!(get(router.clone(), &snap_path, "same-origin").await.0, 200);

    // Correct delete token deletes both snapshot and its card.
    assert!(
        client::delete_static(&conn2, token, id, &delete_token)
            .await
            .unwrap()
    );
    assert_eq!(get(router.clone(), &snap_path, "same-origin").await.0, 404);
    assert_eq!(get(router.clone(), &card_path, "cross-site").await.0, 404);
    // Second delete reports already absent (`false`), without error.
    assert!(
        !client::delete_static(&conn2, token, id, &delete_token)
            .await
            .unwrap()
    );

    // Expiry removes access and frees quota.
    let short_id = [0x44; 16];
    assert!(hub.publish_static(
        "127.0.0.1".parse().unwrap(),
        short_id,
        b"short".to_vec(),
        None,
        delete_hash,
        Duration::from_millis(20),
    ));
    tokio::time::sleep(Duration::from_millis(35)).await;
    let short_path = format!("/v1/snapshot/{}", URL_SAFE_NO_PAD.encode(short_id));
    assert_eq!(get(router.clone(), &short_path, "same-origin").await.0, 404);
    hub.sweep_expired_snapshots();

    quic_task.abort();
}

#[test]
fn in_flight_static_reservations_consume_per_ip_quota_and_release_on_drop() {
    let limits = Limits {
        max_static_share_duration: Duration::from_secs(3600),
        ..Limits::default()
    };
    let hub = Arc::new(Hub::new(limits, crate::hub::Access::Open));
    let ip: std::net::IpAddr = "203.0.113.10".parse().unwrap();
    let other_ip: std::net::IpAddr = "198.51.100.7".parse().unwrap();
    let chunk = 1024 * 1024 + 384 * 1024; // 1.375 MiB (max snapshot + card)

    // Public per-IP byte quota is 4 MiB, so at most 2 concurrent max-sized
    // in-flight uploads can be reserved by one IP; a 3rd would exceed 4 MiB
    // and is rejected before pinning the shared large-message read budget.
    let r1 = hub
        .reserve_static(ip, [1; 16], None, chunk)
        .expect("first reservation fits");
    let r2 = hub
        .reserve_static(ip, [2; 16], None, chunk)
        .expect("second reservation fits");
    assert!(
        hub.reserve_static(ip, [3; 16], None, chunk).is_none(),
        "third concurrent max upload from one IP must be refused by per-IP byte quota"
    );
    // Duplicate snapshot id while in-flight is also rejected.
    assert!(hub.reserve_static(other_ip, [1; 16], None, 64).is_none());
    // Another unrelated IP can still reserve cleanly.
    let other = hub
        .reserve_static(other_ip, [4; 16], None, chunk)
        .expect("other IP keeps its own quota");

    // Dropping a stalled reservation frees the IP's quota immediately.
    drop(r1);
    let r3 = hub
        .reserve_static(ip, [3; 16], Some([0x33; 16]), chunk)
        .expect("freed quota accepts a new upload");
    assert!(r3.commit(
        vec![0xAB; 1024 * 1024],
        Some(([0x33; 16], vec![0xCD; 384 * 1024])),
        [0x55; 32],
        Duration::from_secs(60),
    ));
    assert!(hub.snapshot(&[3; 16]).is_some());
    drop(r2);
    drop(other);
}
