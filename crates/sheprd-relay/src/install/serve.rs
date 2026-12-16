//! The install routes, on a relay that turned them on.

use super::{App, MAX_PACKAGE, Platform, escape, itms_services, manifest_text};
use crate::{
    RouteId, broker,
    metrics::Kind,
    route::{INSTALL_DIAL_SIGNED, install_dial_key},
    splice::{Peer, splice},
    web::Shared,
    wire::Status,
};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Path, Query, Request, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, signature::Signer as _};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt as _, DuplexStream};

/// Bytes buffered between the session and the response.
const PIPE: usize = 256 * 1024;

/// The install routes, for a relay that knows its public name.
///
/// A page on another site cannot reach them from its visitors' browsers,
/// to spend their addresses' dial rate or start dials: iOS fetches the
/// manifest and `.ipa` with no `Sec-Fetch-Site`, while Safari/Chrome
/// opening the page or downloading `.apk` from a link elsewhere is a
/// top-level navigation (or same-origin from the page), which is let
/// through while embedded tags/scripts are refused.
pub(crate) fn routes() -> Router<Shared> {
    let fetched = Router::new()
        .route("/install/{route}/{secret}/manifest.plist", get(manifest))
        .route("/install/{route}/{secret}/app.ipa", get(package_ipa))
        .route_layer(axum::middleware::from_fn(refuse_cross_site));
    let navigated = Router::new()
        .route("/install/{route}/{secret}", get(page))
        .route("/install/{route}/{secret}/app.apk", get(package_apk))
        .route_layer(axum::middleware::from_fn(refuse_embedded));
    navigated.merge(fetched)
}

async fn refuse_cross_site(request: Request, next: Next) -> Response {
    if !crate::ops::same_origin(request.headers()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

/// Refuses a request from another site unless it is a top-level
/// navigation: a link tapped elsewhere opens the page, an image or script
/// tag on another site does not reach it.
async fn refuse_embedded(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let header = |name| {
        headers
            .get(name)
            .and_then(|value: &axum::http::HeaderValue| value.to_str().ok())
    };
    let navigation = header("sec-fetch-mode") == Some("navigate")
        && header("sec-fetch-dest").is_none_or(|dest| dest == "document");
    if !navigation && !crate::ops::same_origin(headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

/// The link's two path parts, when both decode.
fn parts(route: &str, secret: &str) -> Option<(RouteId, [u8; 32])> {
    let route = RouteId::parse(route)?;
    let mut decoded = [0; 32];
    (URL_SAFE_NO_PAD.decode_slice(secret, &mut decoded).ok() == Some(32))
        .then_some((route, decoded))
}

/// The `https://` base of a link's routes on this relay, when it knows its
/// public name and the parts decode. Both parts were checked as base64url,
/// so they need no escaping.
fn base(shared: &Shared, route: &str, secret: &str) -> Option<String> {
    let host = shared.public_host.as_deref()?;
    parts(route, secret)?;
    Some(format!("https://{host}/install/{route}/{secret}"))
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, [(header::CACHE_CONTROL, "no-store")]).into_response()
}

/// Counts a page or manifest fetch as a dial, as cards are.
fn allowed(shared: &Shared, peer: SocketAddr, headers: &HeaderMap) -> bool {
    let address = shared.address(peer, headers);
    match shared.hub.allow_dial(address) {
        crate::bucket::Outcome::Allowed => true,
        // Refused without a ban point: these are public pages, and the
        // rate alone keeps a caller from going too fast.
        crate::bucket::Outcome::Limited => false,
        crate::bucket::Outcome::Full => false,
    }
}

async fn page(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((route, secret)): Path<(String, String)>,
    app: Result<Query<App>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    if !allowed(&shared, peer, &headers) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let (Some(base), Some(Query(app))) = (base(&shared, &route, &secret), app.ok()) else {
        return not_found();
    };
    if !app.is_valid() {
        return not_found();
    }
    let (link, button, platform_label, hint) = match app.platform {
        Platform::Ios => (
            itms_services(&format!("{base}/manifest.plist?{}", app.query())),
            "Install",
            "iOS",
            "Confirm Install in the alert, then check your Home Screen.",
        ),
        Platform::Android => (
            format!("{base}/app.apk?{}", app.query()),
            "Download APK",
            "Android",
            "Open the downloaded APK to install. Allow app installs from this browser if asked.",
        ),
    };
    let title = escape(&app.title);
    let version = escape(&app.version);
    let bundle = escape(&app.bundle);
    let html = format!(
        r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="color-scheme" content="light dark">
<meta name="theme-color" content="#f2f2f7" media="(prefers-color-scheme: light)">
<meta name="theme-color" content="#0b0b0c" media="(prefers-color-scheme: dark)">
<meta name="robots" content="noindex, nofollow">
<title>Install {title}</title>
<style>
:root {{
  color-scheme: light dark;
  --bg: #f2f2f7;
  --card: #ffffff;
  --border: rgba(0, 0, 0, .08);
  --shadow: 0 12px 32px rgba(0, 0, 0, .08);
  --fg: #111113;
  --muted: #6e6e73;
  --pill-bg: rgba(0, 0, 0, .06);
  --accent: #007aff;
  --accent-active: #0062cc;
}}
@media (prefers-color-scheme: dark) {{
  :root {{
    --bg: #0b0b0c;
    --card: #1c1c1e;
    --border: rgba(255, 255, 255, .1);
    --shadow: 0 16px 40px rgba(0, 0, 0, .45);
    --fg: #f5f5f7;
    --muted: #98989d;
    --pill-bg: rgba(255, 255, 255, .1);
    --accent: #0a84ff;
    --accent-active: #006be0;
  }}
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0;
  min-height: 100svh;
  padding: max(1.5rem, env(safe-area-inset-top)) max(1.25rem, env(safe-area-inset-right)) max(1.5rem, env(safe-area-inset-bottom)) max(1.25rem, env(safe-area-inset-left));
  display: flex;
  align-items: center;
  justify-content: center;
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Display", system-ui, sans-serif;
  background: var(--bg);
  color: var(--fg);
  -webkit-font-smoothing: antialiased;
}}
main {{
  width: 100%;
  max-width: 360px;
  padding: 2rem 1.5rem 1.75rem;
  border-radius: 28px;
  background: var(--card);
  border: 1px solid var(--border);
  box-shadow: var(--shadow);
  text-align: center;
}}
h1 {{
  font-size: 1.65rem;
  font-weight: 700;
  letter-spacing: -.02em;
  margin: 0 0 .5rem;
}}
.meta {{
  display: flex;
  align-items: center;
  justify-content: center;
  gap: .5rem;
  margin: 0 0 .35rem;
  color: var(--muted);
  font-size: .95rem;
}}
.pill {{
  display: inline-block;
  padding: .15rem .55rem;
  border-radius: 999px;
  background: var(--pill-bg);
  font-size: .78rem;
  font-weight: 600;
  color: var(--fg);
}}
.bundle {{
  margin: 0 0 1.6rem;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: .78rem;
  color: var(--muted);
  word-break: break-all;
}}
a.install {{
  display: flex;
  align-items: center;
  justify-content: center;
  width: 100%;
  min-height: 52px;
  padding: .85rem 1.5rem;
  border-radius: 16px;
  background: var(--accent);
  color: #fff;
  text-decoration: none;
  font-weight: 600;
  font-size: 1.0625rem;
  transition: transform .12s ease, background-color .12s ease;
}}
a.install:active {{
  transform: scale(.985);
  background: var(--accent-active);
}}
.hint {{
  margin: 1.15rem 0 0;
  color: var(--muted);
  font-size: .85rem;
  line-height: 1.45;
}}
.expiry {{
  margin: .9rem 0 0;
  padding-top: .9rem;
  border-top: 1px solid var(--border);
  color: var(--muted);
  font-size: .78rem;
}}
</style>
</head>
<body>
<main>
<p>This relay does not verify the app or its publisher. Install only from a source you trust.</p>
<h1>{title}</h1>
<p class="meta"><span>Version {version}</span><span class="pill">{platform_label}</span></p>
<p class="bundle">{bundle}</p>
<a class="install" href="{link}">{button}</a>
<p class="hint">{hint}</p>
<p class="expiry">Over-the-air link · expires 1 hour after creation or refresh on the computer</p>
</main>
</body>
</html>
"##,
        link = escape(&link),
    );
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'",
            ),
        ],
        html,
    )
        .into_response()
}

async fn manifest(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((route, secret)): Path<(String, String)>,
    app: Result<Query<App>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    if !allowed(&shared, peer, &headers) {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    let (Some(base), Some(Query(app))) = (base(&shared, &route, &secret), app.ok()) else {
        return not_found();
    };
    if !app.is_valid() || app.platform != Platform::Ios {
        return not_found();
    }
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/xml"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (
                header::CONTENT_SECURITY_POLICY,
                "default-src 'none'; sandbox",
            ),
        ],
        manifest_text(&app, &format!("{base}/app.ipa")),
    )
        .into_response()
}

async fn package_ipa(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((route, secret)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    package(
        shared,
        peer,
        route,
        secret,
        headers,
        "application/octet-stream",
        "attachment; filename=\"app.ipa\"".to_owned(),
    )
    .await
}

async fn package_apk(
    State(shared): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((route, secret)): Path<(String, String)>,
    app: Result<Query<App>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    let name = app
        .ok()
        .filter(|Query(app)| app.is_valid())
        .map_or_else(|| "app".to_owned(), |Query(app)| apk_stem(&app.title));
    package(
        shared,
        peer,
        route,
        secret,
        headers,
        "application/vnd.android.package-archive",
        format!("attachment; filename=\"{name}.apk\""),
    )
    .await
}

/// The downloaded APK's name without `.apk`, from the link's title: each
/// build saves under its own name rather than `app (2).apk`. Anything but
/// ASCII letters, digits, `.`, `-`, and `_` becomes `-`, so the header
/// needs no quoting.
fn apk_stem(title: &str) -> String {
    let stem: String = title
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(['.', '-']);
    if stem.is_empty() {
        "app".to_owned()
    } else {
        stem.to_owned()
    }
}

async fn package(
    shared: Shared,
    peer: SocketAddr,
    route: String,
    secret: String,
    headers: HeaderMap,
    content_type: &'static str,
    content_disposition: String,
) -> Response {
    let hub = &shared.hub;
    let address = shared.address(peer, &headers);
    let Some((route, secret)) = parts(&route, &secret) else {
        // Not counted toward a ban: a public download link may be
        // mistyped, and a page elsewhere must not earn its visitors bans.
        return not_found();
    };
    let Ok(permit) = hub.admit(address, Kind::Dial) else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // The relay holds the key, so this proof shows only that it is well
    // formed; the dial is let through only if the computer names it.
    let key = install_dial_key(&secret);
    let mut public = [0; crate::wire::KEY_LEN];
    public.copy_from_slice(key.verifying_key().to_sec1_point(true).as_bytes());
    let signed = [INSTALL_DIAL_SIGNED, route.as_bytes()].concat();
    let signature: Signature = key.sign(&signed);
    let signature: [u8; 64] = signature.to_bytes().into();
    let (accepted, session) =
        match broker::dial(hub, address, route, &public, &signature, &signed).await {
            Ok(dialed) => dialed,
            Err(Status::Offline) => return not_found(),
            Err(Status::Limited) => return StatusCode::TOO_MANY_REQUESTS.into_response(),
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        };
    let (mut ours, theirs) = tokio::io::duplex(PIPE);
    let held = (permit, accepted.permit, accepted.window);
    tokio::spawn(async move {
        let _held = held;
        splice(Peer::Pipe(theirs), accepted.peer, session).await;
    });
    let mut length = [0; 8];
    let wait = shared.hub.limits.accept_timeout;
    let read = tokio::time::timeout(wait, ours.read_exact(&mut length)).await;
    let length = u64::from_be_bytes(length);
    if !matches!(read, Ok(Ok(_))) || length == 0 || length > MAX_PACKAGE {
        return not_found();
    }
    let body = Body::from_stream(chunks(ours, length));
    (
        StatusCode::OK,
        [
            (header::CONTENT_LENGTH, length.to_string()),
            (header::CONTENT_TYPE, content_type.to_owned()),
            (header::CONTENT_DISPOSITION, content_disposition),
            (header::CACHE_CONTROL, "no-store".to_owned()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
        ],
        body,
    )
        .into_response()
}

/// `length` bytes from the pipe, in chunks; an error when it ends early,
/// so the response breaks off rather than look whole.
fn chunks(
    pipe: DuplexStream,
    length: u64,
) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    futures_util::stream::try_unfold((pipe, length), |(mut pipe, left)| async move {
        if left == 0 {
            return Ok(None);
        }
        let mut bytes = vec![0; usize::try_from(left.min(PIPE as u64)).unwrap_or(PIPE)];
        let n = pipe.read(&mut bytes).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        bytes.truncate(n);
        Ok(Some((Bytes::from(bytes), (pipe, left - n as u64))))
    })
}

#[cfg(test)]
mod tests {
    use super::apk_stem;

    #[test]
    fn apk_stem_keeps_safe_characters_and_falls_back_to_app() {
        assert_eq!(
            apk_stem("Sheprd-android-202612091639-debug"),
            "Sheprd-android-202612091639-debug"
        );
        assert_eq!(apk_stem("Sheprd \"beta\"/1.0"), "Sheprd--beta--1.0");
        assert_eq!(apk_stem("..éé.."), "app");
        assert_eq!(apk_stem("  "), "app");
    }
}
