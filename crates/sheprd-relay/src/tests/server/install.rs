use super::*;
use crate::{
    hub::Accepted,
    install::{App, Platform, itms_services, manifest_text},
    route::install_dial_key,
    splice::Peer,
};
use axum::{body::Body, extract::connect_info::MockConnectInfo, http::Request};
use http_body_util::BodyExt;
use tokio::io::AsyncWriteExt as _;
use tower::ServiceExt;

fn relay(on: bool) -> (axum::Router, Arc<Hub>) {
    let options = Options {
        install_links: on,
        listen_token: Some("unit-test-listen-token".into()),
        public_host: Some("relay.example".into()),
        ..Options::default()
    };
    let (app, hub) = app(&options, None).unwrap();
    (
        app.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443)))),
        hub,
    )
}

async fn get(app: &axum::Router, path: &str) -> (u16, axum::http::HeaderMap, Vec<u8>) {
    let request = Request::get(path).body(Body::empty()).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, headers, body.to_vec())
}

const SECRET: [u8; 32] = [7; 32];
const QUERY: &str = "b=so.pen.app&v=202612061200&t=Sheprd+%3Cdev%3E";

fn link(route: &RouteId) -> String {
    format!("/install/{route}/{}", URL_SAFE_NO_PAD.encode(SECRET))
}

#[tokio::test]
async fn install_links_are_off_unless_turned_on() {
    let route = RouteId::from_bytes([1; 32]);
    for on in [false, true] {
        let (app, _hub) = relay(on);
        let (_, _, body) = get(&app, "/v1/info").await;
        let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
        assert_eq!(info.install_links, on);
        let (status, _, _) = get(&app, &format!("{}?{QUERY}", link(&route))).await;
        assert_eq!(status, if on { 200 } else { 404 });
    }
    assert!(matches!(
        app(
            &Options {
                install_links: true,
                ..Options::default()
            },
            None
        ),
        Err(crate::Error::InstallNeedsToken)
    ));
    let (router, _) = relay(true);
    let (status, _, bytes) = get(
        &router,
        &format!("{}?b=example.app&v=1&t=Demo", link(&route)),
    )
    .await;
    assert_eq!(status, 200);
    let page = String::from_utf8(bytes).unwrap();
    assert!(!page.contains("Sheprd"));
    assert!(page.contains("does not verify"));
    // Without a public name, no link could name the relay.
    let options = Options {
        install_links: true,
        listen_token: Some("unit-test-listen-token".into()),
        ..Options::default()
    };
    let (app, _) = app(&options, None).unwrap();
    let app = app.layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 443))));
    let (_, _, body) = get(&app, "/v1/info").await;
    let info: crate::endpoint::Info = serde_json::from_slice(&body).unwrap();
    assert!(!info.install_links);
}

#[tokio::test]
async fn an_install_link_writes_its_page_and_manifest_from_its_query_escaped() {
    let (app, _hub) = relay(true);
    let route = RouteId::from_bytes([1; 32]);
    let base = format!("https://relay.example{}", link(&route));
    let (status, headers, body) = get(&app, &format!("{}?{QUERY}", link(&route))).await;
    assert_eq!(status, 200);
    assert_eq!(headers["cache-control"], "no-store");
    let page = String::from_utf8(body).unwrap();
    assert!(page.contains("<h1>Sheprd &lt;dev&gt;</h1>"));
    assert!(page.contains(r#"<meta name="color-scheme" content="light dark">"#));
    assert!(page.contains(
        r##"<meta name="theme-color" content="#f2f2f7" media="(prefers-color-scheme: light)">"##
    ));
    assert!(page.contains(r#"<span class="pill">iOS</span>"#));
    assert!(page.contains(r#"<p class="bundle">so.pen.app</p>"#));
    assert!(page.contains("expires 1 hour after creation or refresh on the computer"));
    let install = itms_services(&format!("{base}/manifest.plist?{QUERY}"));
    assert!(install.starts_with("itms-services://?action=download-manifest&url=https%3A%2F%2F"));
    assert!(page.contains(&format!("href=\"{}\"", install.replace('&', "&amp;"))));

    let path = format!("{}/manifest.plist?{QUERY}", link(&route));
    let (status, headers, body) = get(&app, &path).await;
    assert_eq!(status, 200);
    assert_eq!(headers["content-type"], "application/xml");
    let manifest = String::from_utf8(body).unwrap();
    let app_info = App {
        bundle: "so.pen.app".into(),
        version: "202612061200".into(),
        title: "Sheprd <dev>".into(),
        platform: Platform::Ios,
    };
    assert_eq!(
        manifest,
        manifest_text(&app_info, &format!("{base}/app.ipa"))
    );
    assert!(manifest.contains("<string>Sheprd &lt;dev&gt;</string>"));
    assert!(manifest.contains(&format!("<string>{base}/app.ipa</string>")));

    // A query iOS could not take, or the relay could not write safely.
    for query in [
        "",
        "b=so.pen.app&v=1",
        "b=so%2Fpen&v=1&t=x",
        "b=so.pen&v=1%3Cx&t=x",
        "b=so.pen&v=1&t=a%0Ab",
        "b=so.pen&v=1&t=%20",
    ] {
        for suffix in ["", "/manifest.plist"] {
            let (status, _, _) = get(&app, &format!("{}{suffix}?{query}", link(&route))).await;
            assert_eq!(status, 404, "{suffix}?{query}");
        }
    }
    let (status, _, _) = get(&app, &format!("/install/nope/{}?{QUERY}", "x".repeat(43))).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn an_install_link_fetches_the_app_from_the_computer_naming_its_key() {
    let (app, hub) = relay(true);
    let route = RouteId::from_bytes([1; 32]);
    let mut listener = hub.register(route, "127.0.0.2".parse().unwrap()).unwrap();
    let path = format!("{}/app.ipa", link(&route));
    // Until the computer names the link's key, the relay cannot reach it.
    assert_eq!(get(&app, &path).await.0, 404);

    let key = public(&install_dial_key(&SECRET));
    listener.set_dial_keys(&[key]);
    let fetch = tokio::spawn({
        let (app, path) = (app.clone(), path.clone());
        async move { get(&app, &path).await }
    });
    let incoming = listener.incoming.recv().await.unwrap();
    assert_eq!(incoming.key, key);
    let accepted = hub.accept(incoming.session).unwrap();
    let (mut computer, relay_end) = tokio::io::duplex(64);
    accepted
        .send(Accepted {
            peer: Peer::Pipe(relay_end),
            permit: None,
            window: None,
        })
        .unwrap();
    let package = b"PK\x03\x04 an app of some bytes".repeat(10);
    let length = u64::try_from(package.len()).unwrap();
    computer.write_all(&length.to_be_bytes()).await.unwrap();
    computer.write_all(&package).await.unwrap();
    computer.shutdown().await.unwrap();
    let (status, headers, body) = fetch.await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(headers["content-length"], package.len().to_string());
    assert_eq!(headers["content-type"], "application/octet-stream");
    assert_eq!(body, package);

    // A computer that answers nothing, or zero bytes, serves no app.
    let fetch = tokio::spawn({
        let (app, path) = (app.clone(), path.clone());
        async move { get(&app, &path).await }
    });
    let incoming = listener.incoming.recv().await.unwrap();
    let accepted = hub.accept(incoming.session).unwrap();
    let (mut computer, relay_end) = tokio::io::duplex(64);
    accepted
        .send(Accepted {
            peer: Peer::Pipe(relay_end),
            permit: None,
            window: None,
        })
        .unwrap();
    computer.write_all(&0u64.to_be_bytes()).await.unwrap();
    computer.shutdown().await.unwrap();
    assert_eq!(fetch.await.unwrap().0, 404);
}

async fn get_with(app: &axum::Router, path: &str, headers: &[(&str, &str)]) -> u16 {
    let mut request = Request::get(path);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await;
    response.unwrap().status().as_u16()
}

#[tokio::test]
async fn another_site_cannot_reach_install_routes_or_earn_its_visitors_bans() {
    let (app, hub) = relay(true);
    let route = RouteId::from_bytes([1; 32]);
    let page = format!("{}?{QUERY}", link(&route));
    let manifest = format!("{}/manifest.plist?{QUERY}", link(&route));
    let package = format!("{}/app.ipa", link(&route));
    let embedded = [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "no-cors"),
        ("sec-fetch-dest", "image"),
    ];
    for path in [&page, &manifest, &package] {
        assert_eq!(get_with(&app, path, &embedded).await, 403, "{path}");
    }
    // A link tapped on another site opens the page; iOS fetches the rest
    // with no fetch metadata at all.
    let navigation = [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
    ];
    assert_eq!(get_with(&app, &page, &navigation).await, 200);
    assert_eq!(get_with(&app, &manifest, &[]).await, 200);

    // Mistyped links answer 404 and cost no ban points, however many.
    let address = "127.0.0.1".parse().unwrap();
    for _ in 0..20 {
        let status = get_with(&app, "/install/nope/nope/app.ipa", &[]).await;
        assert!(matches!(status, 404 | 429), "{status}");
    }
    assert!(!hub.is_banned(address));
}

#[tokio::test]
async fn an_android_install_link_serves_a_download_page_and_apk() {
    let (app, hub) = relay(true);
    let route = RouteId::from_bytes([2; 32]);
    let android_query = "b=org.sheprd.remote&v=1.0.0-debug&t=Sheprd&p=android";
    let base = format!("https://relay.example{}", link(&route));

    let (status, _, body) = get(&app, &format!("{}?{android_query}", link(&route))).await;
    assert_eq!(status, 200);
    let page = String::from_utf8(body).unwrap();
    assert!(page.contains("<h1>Sheprd</h1>"));
    assert!(page.contains("Version 1.0.0-debug"));
    // The download link carries the query, so the APK saves under the build's own name.
    let escaped_query = android_query.replace('&', "&amp;");
    assert!(page.contains(&format!("href=\"{base}/app.apk?{escaped_query}\"")));
    assert!(!page.contains("itms-services://"));

    // Android has no iOS manifest, and unknown platforms are refused.
    assert_eq!(
        get(
            &app,
            &format!("{}/manifest.plist?{android_query}", link(&route))
        )
        .await
        .0,
        404
    );
    assert_eq!(
        get(
            &app,
            &format!("{}?b=org.sheprd&v=1&t=Sheprd&p=other", link(&route))
        )
        .await
        .0,
        404
    );

    // Embedded cross-site requests to app.apk are refused; top-level navigation works.
    let apk_path = format!(
        "{}/app.apk?b=org.sheprd.remote&v=1.0&t=Sheprd%20android%201.0%2Fdebug&p=android",
        link(&route)
    );
    let embedded = [
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "no-cors"),
        ("sec-fetch-dest", "image"),
    ];
    assert_eq!(get_with(&app, &apk_path, &embedded).await, 403);

    let mut listener = hub.register(route, "127.0.0.2".parse().unwrap()).unwrap();
    let key = public(&install_dial_key(&SECRET));
    listener.set_dial_keys(&[key]);
    let fetch = tokio::spawn({
        let (app, apk_path) = (app.clone(), apk_path.clone());
        async move { get(&app, &apk_path).await }
    });
    let incoming = listener.incoming.recv().await.unwrap();
    let accepted = hub.accept(incoming.session).unwrap();
    let (mut computer, relay_end) = tokio::io::duplex(64);
    accepted
        .send(Accepted {
            peer: Peer::Pipe(relay_end),
            permit: None,
            window: None,
        })
        .unwrap();
    let apk = b"PK\x03\x04 android apk bytes";
    computer
        .write_all(&(apk.len() as u64).to_be_bytes())
        .await
        .unwrap();
    computer.write_all(apk).await.unwrap();
    computer.shutdown().await.unwrap();
    let (status, headers, body) = fetch.await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(
        headers["content-type"],
        "application/vnd.android.package-archive"
    );
    assert_eq!(
        headers["content-disposition"],
        "attachment; filename=\"Sheprd-android-1.0-debug.apk\""
    );
    assert_eq!(body, apk);
}
