//! Starting the relay: QUIC, its HTTP routes and dashboard, and its
//! metrics port.

pub(crate) mod capped;

use crate::ops::{bearer, metrics::CONTENT_TYPE};
use crate::{
    Error, Options, Result,
    dashboard::{self, auth::Account, lockout::Lockout},
    endpoint::QuicInfo,
    guard::{Cidr, parse_list},
    hub::{Access, Hub},
    quic::{self, tls::Identity},
    secret::Secret,
    web::{self, Shared, Source},
    web_share::{
        Zone,
        dns::{self, Authority},
        edge::{self, Edge},
    },
};
use axum::{
    Router,
    extract::{ConnectInfo, State},
    http::header,
    response::{IntoResponse, Response},
    routing::get,
    serve::ListenerExt,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use capped::Capped;
use secrecy::ExposeSecret;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use tokio::net::TcpListener;

/// HTTP connections beyond the hub's sockets: plain requests such as
/// `/v1/info` and the dashboard, in all and from one caller.
const HTTP_HEADROOM: usize = 1_024;
const HTTP_HEADROOM_PER_CALLER: usize = 16;

/// The shortest listen or metrics token the relay accepts.
const MIN_TOKEN: usize = 16;

/// The relay's HTTP routes and, with a token, the dashboard. `quic` is
/// what `/v1/info` says about QUIC.
pub fn app(options: &Options, quic: Option<QuicInfo>) -> Result<(Router, Arc<Hub>)> {
    let share_viewer = options.share_viewer && options.public_host.is_some() && quic.is_some();
    let access = access(options)?;
    if options.install_links && !access.requires_token() {
        return Err(Error::InstallNeedsToken);
    }
    tracing::info!(
        listen_token = access.requires_token(),
        "relay access policy"
    );
    let mut limits = options.limits;
    limits.max_static_share_duration =
        options.resolved_static_share_duration(share_viewer, access.requires_token());
    let mut hub = Hub::new(limits, access).with_web_zone(options.web_zone.clone());
    hub.share_viewer = share_viewer;
    let hub = Arc::new(hub);
    let shared = Shared {
        share_viewer,
        hub: Arc::clone(&hub),
        install_links: options.install_links && options.public_host.is_some(),
        public_host: options.public_host.as_deref().map(Arc::from),
        quic,
        source: source(options),
    };
    let mut router = web::router(shared.clone());
    if shared.share_viewer {
        router = router.merge(crate::viewer::router());
    }
    if let Some(token) = &options.dashboard_token {
        let account = Account::new(token.expose_secret())?;
        router = router.merge(dashboard::router(shared.clone(), account));
    }
    hub.guard.set_manual(options.bans.clone());
    // Bans apply to every route, the dashboard included.
    let router = router.layer(axum::middleware::from_fn_with_state(
        shared,
        web::refuse_banned,
    ));
    Ok((router, hub))
}

/// Where callers' addresses come from, for per-address limits.
fn source(options: &Options) -> Source {
    let header = options
        .client_ip_header
        .as_deref()
        .and_then(|name| axum::http::HeaderName::from_bytes(name.as_bytes()).ok());
    match (header, options.behind_proxy) {
        (Some(header), _) => Source::Header(header),
        (None, true) => Source::Proxy,
        (None, false) => Source::Peer,
    }
}

/// Who may listen: anyone, unless the operator set listen tokens.
fn access(options: &Options) -> Result<Access> {
    let Some(tokens) = &options.listen_token else {
        return Ok(Access::Open);
    };
    Access::tokens(tokens.expose_secret())
}

/// What the metrics port's routes share.
#[derive(Clone, Debug)]
struct MetricsState {
    hub: Arc<Hub>,
    /// Wrong tokens per caller, as the dashboard counts them: three block
    /// the caller for 15 minutes, unchecked, so the token cannot be
    /// guessed at the port's speed.
    lockout: Arc<Lockout>,
    token: Option<Arc<Secret>>,
}

/// The metrics port's routes.
pub fn metrics_app(hub: Arc<Hub>, token: Option<Secret>) -> Router {
    Router::new()
        .route("/metrics", get(metrics))
        .with_state(MetricsState {
            hub,
            lockout: Arc::default(),
            token: token.map(Arc::new),
        })
}

async fn metrics(State(state): State<MetricsState>, request: axum::extract::Request) -> Response {
    let MetricsState {
        hub,
        lockout,
        token,
    } = state;
    if let Some(token) = token {
        // Served with the caller's address; a router used without one
        // counts every caller as one.
        let caller = request
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map_or(IpAddr::from([0, 0, 0, 0]), |info| info.0.ip());
        if let Err(status) = bearer(&lockout, caller, request.headers(), |given| {
            token.matches(given)
        }) {
            return status.into_response();
        }
    }
    (
        [(header::CONTENT_TYPE, CONTENT_TYPE)],
        crate::metrics::with_neutral_names(&(hub.metrics.render() + &banned_now(&hub))),
    )
        .into_response()
}

/// The gauge of addresses banned now, which only the guard knows.
fn banned_now(hub: &Hub) -> String {
    let active = hub.guard.active(std::time::Instant::now());
    format!(
        "# HELP sheprd_relay_banned Addresses banned automatically now.\n\
         # TYPE sheprd_relay_banned gauge\nsheprd_relay_banned {active}\n"
    )
}

/// Keeps the guard's manual ranges in step with `file` (and `--ban`),
/// re-reading it every [`BAN_FILE_EVERY`] and ending what newly falls in
/// them. A missing or unreadable file keeps the last good list.
pub(crate) async fn watch_ban_file(hub: Arc<Hub>, file: std::path::PathBuf, fixed: Vec<Cidr>) {
    let mut ticks = tokio::time::interval(BAN_FILE_EVERY);
    let mut last: Option<String> = None;
    // Warned once each time reading starts failing, not every 30 s.
    let mut failing = false;
    loop {
        ticks.tick().await;
        let path = file.clone();
        let read = tokio::task::spawn_blocking(move || std::fs::read_to_string(path)).await;
        let text = match read {
            Ok(Ok(text)) => text,
            Ok(Err(error)) => {
                if !failing {
                    tracing::warn!(%error, "could not read the ban file; keeping its last bans");
                    failing = true;
                }
                continue;
            }
            Err(_) => continue,
        };
        failing = false;
        if last.as_ref() == Some(&text) {
            continue;
        }
        let (ranges, bad) = parse_list(&text);
        if !bad.is_empty() {
            tracing::warn!(entries = ?bad, "some ban file entries are not addresses or ranges");
        }
        tracing::info!(ranges = ranges.len(), "loaded the ban file");
        let all: Vec<Cidr> = fixed.iter().copied().chain(ranges).collect();
        hub.guard.set_manual(all.clone());
        hub.sweep();
        last = Some(text);
    }
}

/// Re-reads the listen token file every [`BAN_FILE_EVERY`], so tokens can
/// be added and revoked without a restart ([`reload_token_file`]).
async fn watch_token_file(hub: Arc<Hub>, file: std::path::PathBuf) {
    let mut ticks = tokio::time::interval(BAN_FILE_EVERY);
    let mut last: Option<String> = None;
    loop {
        ticks.tick().await;
        let (hub, file) = (Arc::clone(&hub), file.clone());
        // Reading the file is blocking I/O; so is the hub's lock, briefly.
        let reloaded = tokio::task::spawn_blocking(move || {
            reload_token_file(&hub, &file, &mut last);
            last
        })
        .await;
        let Ok(reloaded) = reloaded else {
            return;
        };
        last = reloaded;
    }
}

/// One look at the listen token file: when it changed since `last`, its
/// tokens replace the hub's and a revoked token's listeners close. An
/// empty file must persist across two polls. Read errors keep the last tokens.
pub(crate) fn reload_token_file(hub: &Hub, file: &std::path::Path, last: &mut Option<String>) {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) => {
            *last = None;
            tracing::warn!(%error, "could not read the listen token file; keeping its last tokens");
            return;
        }
    };
    if text.trim().is_empty() {
        if last.as_ref() != Some(&text) {
            *last = Some(text);
            return;
        }
    } else if last.as_ref() == Some(&text) {
        return;
    }
    match hub.access.replace(&text) {
        Ok(kept) => {
            tracing::info!(tokens = kept.len(), "loaded the listen token file");
            hub.keep_tokens(&kept);
        }
        Err(error) => {
            tracing::warn!(%error, "the listen token file is not usable; keeping its last tokens");
        }
    }
    *last = Some(text);
}

/// How often the ban file is re-read.
const BAN_FILE_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

fn strong(token: &str, name: &'static str) -> Result<()> {
    if token.chars().count() < MIN_TOKEN {
        return Err(Error::WeakSecret {
            min: MIN_TOKEN,
            name,
        });
    }
    Ok(())
}

async fn bind(address: SocketAddr) -> Result<TcpListener> {
    TcpListener::bind(address)
        .await
        .map_err(|source| Error::Bind { address, source })
}

/// Runs the relay until it is told to stop.
pub async fn serve(options: Options) -> Result<()> {
    if let Some(zone) = &options.web_zone {
        check_web_zone(&options, zone)?;
    }
    let quic = options
        .quic
        .map(|address| bind_quic(address, options.quic_port, options.quic_identity.as_deref()))
        .transpose()?;
    let (router, hub) = app(&options, quic.as_ref().map(|(_, info)| info.clone()))?;
    if let Some(file) = options.ban_file.clone() {
        tokio::spawn(watch_ban_file(Arc::clone(&hub), file, options.bans.clone()));
    }
    if let Some(file) = options.listen_token_file.clone() {
        tokio::spawn(watch_token_file(Arc::clone(&hub), file));
    }
    if hub.static_share_max_secs() > 0 {
        let sweep_hub = Arc::clone(&hub);
        tokio::spawn(async move {
            let mut ticks = tokio::time::interval(std::time::Duration::from_secs(60));
            ticks.tick().await;
            loop {
                ticks.tick().await;
                sweep_hub.sweep_expired_snapshots();
            }
        });
    }
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        commit = crate::commit().unwrap_or("unknown"),
        "starting the relay"
    );
    if !options.limits.auto_ban {
        tracing::info!("automatic bans are off");
    }
    if let Some((endpoint, info)) = &quic {
        tokio::spawn(quic::run(endpoint.clone(), Arc::clone(&hub)));
        tracing::info!(port = info.port, pin = %info.pin, "serving QUIC");
    } else {
        tracing::info!("QUIC is off: clients use the WebSocket fallback");
    }
    let metrics_token = options
        .metrics_token
        .as_ref()
        .map(ExposeSecret::expose_secret)
        .map(|token| {
            strong(token, "the metrics token")?;
            Ok::<_, Error>(Secret::new(token.as_bytes())?)
        })
        .transpose()?;
    let listener = bind(options.listen).await?;
    if let Some(address) = options.metrics {
        let metrics = bind(address).await?;
        let app = metrics_app(Arc::clone(&hub), metrics_token);
        tokio::spawn(async move {
            let app = app.into_make_service_with_connect_info::<SocketAddr>();
            if let Err(error) = axum::serve(metrics, app)
                .with_graceful_shutdown(stopped())
                .await
            {
                tracing::error!(%error, "the metrics server stopped");
            }
        });
        tracing::info!(%address, "serving /metrics");
    }
    if let Some(zone) = &options.web_zone {
        serve_web(&options, zone, &hub).await?;
    }
    if options.public_host.is_none() {
        tracing::warn!("the WebSocket fallback is off: set RELAY_PUBLIC_HOST to the relay's name");
    }
    if options.dashboard_token.is_some() {
        tracing::info!("the dashboard is at /dashboard");
    } else {
        tracing::info!("the dashboard is off: set RELAY_DASHBOARD_TOKEN to turn it on");
    }
    tracing::info!(
        address = %options.listen,
        limits = ?options.limits,
        "the relay is listening"
    );
    // Room for every socket the hub admits, and plain requests beside.
    let total = options.limits.max_connections.saturating_add(HTTP_HEADROOM);
    // Behind a proxy every connection is the proxy's, so only the total
    // applies here; the hub limits callers by the address it reports.
    let per_caller = (source(&options) == Source::Peer).then(|| {
        options
            .limits
            .max_connections_per_ip
            .saturating_add(HTTP_HEADROOM_PER_CALLER)
    });
    let idle = options.limits.idle_timeout;
    let listener = Capped::new(listener, total, per_caller, idle).tap_io(|_| ());
    let (stop, stopping) = tokio::sync::oneshot::channel();
    let http = IntoFuture::into_future(
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopping.await;
        }),
    );
    tokio::pin!(http);
    tokio::select! {
        result = &mut http => result.map_err(Error::Serve)?,
        () = stopped() => {
            let _ = stop.send(());
            if let Ok(result) = tokio::time::timeout(std::time::Duration::from_secs(3), http).await {
                result.map_err(Error::Serve)?;
            }
        }
    }
    if let Some((endpoint, _)) = quic {
        endpoint.close(quinn::VarInt::from_u32(crate::wire::code::SHUTDOWN), b"");
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), endpoint.wait_idle()).await;
    }
    Ok(())
}

/// Checks browser site-isolation acknowledgement before serving web shares
/// under `zone`. Every relay with a web zone — open or token-protected —
/// must confirm `*.ZONE` is on the Public Suffix List (`--web-zone-isolated`)
/// so one listener cannot toss cookies onto another's share or the parent
/// registered domain.
pub(crate) fn check_web_zone(options: &Options, zone: &Zone) -> Result<()> {
    if options.web_zone_isolated {
        return Ok(());
    }
    Err(Error::UnisolatedWebZone {
        zone: zone.to_string(),
    })
}

/// Starts web shares under `zone`: the TCP port browsers reach, routed by
/// TLS server name, and the zone's DNS.
async fn serve_web(options: &Options, zone: &Zone, hub: &Arc<Hub>) -> Result<()> {
    let edge = Edge {
        hub: Arc::clone(hub),
        zone: zone.clone(),
        fallback: options.web_fallback.as_deref().map(Arc::from),
    };
    let listener = bind(options.web_listen).await?;
    tokio::spawn(edge::run(listener, Arc::new(edge)));
    tracing::info!(address = %options.web_listen, zone = %zone, "serving web shares");
    if options.web_fallback.is_none() {
        tracing::info!("web share port: other names are closed (no --web-fallback)");
    }
    let Some(address) = options.web_dns else {
        tracing::warn!("the web zone's DNS is off: something else must answer for it");
        return Ok(());
    };
    if options.web_addresses.is_empty() {
        tracing::warn!("no --web-address: share names will not resolve");
    }
    let authority = Arc::new(Authority {
        hub: Arc::clone(hub),
        zone: zone.clone(),
        addresses: options.web_addresses.clone(),
    });
    let udp = tokio::net::UdpSocket::bind(address)
        .await
        .map_err(|source| Error::Bind { address, source })?;
    tokio::spawn(dns::serve_udp(udp, Arc::clone(&authority)));
    tokio::spawn(dns::serve_tcp(bind(address).await?, authority));
    tracing::info!(%address, "serving the web zone's DNS");
    Ok(())
}

/// Binds QUIC on `address` with the identity kept in `identity`, or a
/// fresh one; what clients learn of it.
pub fn bind_quic(
    address: SocketAddr,
    port: Option<u16>,
    identity: Option<&std::path::Path>,
) -> Result<(quinn::Endpoint, QuicInfo)> {
    let identity = match identity {
        Some(directory) => Identity::kept(directory)?,
        None => Identity::generate()?,
    };
    let endpoint = quic::bind(address, &identity)?;
    let bound = endpoint
        .local_addr()
        .map_err(|source| quic::Error::Bind { address, source })?;
    let info = QuicInfo {
        pin: URL_SAFE_NO_PAD.encode(identity.pin),
        port: port.unwrap_or(bound.port()),
    };
    Ok((endpoint, info))
}

/// Resolves on Ctrl-C or, where there is one, `SIGTERM`, which is what
/// `docker stop` sends.
async fn stopped() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
