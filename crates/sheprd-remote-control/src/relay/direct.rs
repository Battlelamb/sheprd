//! A direct tunnel: a fleet member on the local network reaches this
//! computer's HTTPS port with `crate::desktop::direct::MARKER` and runs the
//! same tunnel a relay would carry. Without a relay, nothing checked a dial
//! key first, so the handshake admits fleet members alone, and the session
//! is then the one a relay delivers: the purpose byte, the proof of the
//! member's fleet key, and SSH only where the fleet grants it.

use super::{Relays, Result, serve};
use crate::web::Shared;
use sheprd_tunnel::{Responder, stream};

/// Serves one direct tunnel connection, its marker read, until either side
/// closes. Failures end it alone; the log names no address or key.
pub(crate) async fn session(relays: &Relays, state: Shared, tcp: tokio::net::TcpStream) {
    if let Err(error) = serve(relays, &state, tcp).await {
        serve::ended(&error);
    }
}

async fn serve(relays: &Relays, state: &Shared, tcp: tokio::net::TcpStream) -> Result<()> {
    let Some(fleet) = state.fleet.clone() else {
        return Ok(());
    };
    let route = relays.keys.route();
    let responder = Responder::session(&relays.keys.tunnel, route.as_bytes())?;
    let admits = |remote: &[u8; 32]| crate::fleet::grants::peer(&fleet, remote).is_some();
    let accepted = tokio::time::timeout(serve::HANDSHAKE, stream::accept(tcp, responder, admits))
        .await
        .map_err(|_| sheprd_tunnel::Error::Closed)??;
    // A paired phone's key never stands for a member, as over a relay.
    if serve::paired_phone(state, &accepted.remote) {
        return Ok(());
    }
    let Some(peer) = crate::fleet::grants::peer(&fleet, &accepted.remote) else {
        return Ok(());
    };
    serve::fleet_session(
        state,
        &fleet,
        None,
        peer,
        (&accepted.remote, &accepted.hash),
        accepted.io,
    )
    .await
}
