//! Anonymous read-only invitation links for a single configured relay.
//! Parsing is offline. The caller supplies the relay it already trusts.
//!
//! A long link carries the whole credential envelope in its fragment. A short
//! one carries only a random secret: the relay holds the envelope sealed under
//! it ([`sheprd_tunnel::sealed`]), filed under an id derived from it, and the
//! browser guest fetches and opens it. The relay never sees the secret.

use crate::sharing::{Capability, Error, Invitation, Result, gateway::Offer};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use p256::ecdsa::SigningKey;
use secrecy::{ExposeSecret, SecretBox, SecretString};
use sheprd_chat_protocol::sharing::admission::{
    Envelope, MAX_LINK_BYTES, VIEWER_PATH, join_fragment, split_fragment,
};
use sheprd_relay::{
    Endpoint, RouteId,
    wire::{InvitationId, MAX_INVITATION},
};
use sheprd_tunnel::{Identity, sealed};

/// What the relay must hold for a short link, and the secret that opens it.
pub struct Sealed {
    pub id: InvitationId,
    pub sealed: Vec<u8>,
    secret: SecretBox<[u8; sealed::SECRET_LEN]>,
}

impl Sealed {
    /// The short link, naming `card` when the relay holds one for it.
    pub fn link(&self, relay: &Endpoint, card: Option<&InvitationId>) -> SecretString {
        let fragment = URL_SAFE_NO_PAD.encode(self.secret.expose_secret());
        let card = card
            .map(|id| URL_SAFE_NO_PAD.encode(id))
            .unwrap_or_default();
        format!("{relay}{VIEWER_PATH}{card}#{fragment}").into()
    }
}

/// Make a copyable link after the relay acknowledges the grant's offer.
/// `dots` breaks the fragment for link detectors; only a relay whose viewer
/// reads them gets them (one that advertises `invitations`).
pub fn encode(
    relay: &Endpoint,
    invite: &Invitation,
    offer: &Offer,
    dots: bool,
) -> Result<SecretString> {
    let encoded = URL_SAFE_NO_PAD.encode(envelope(relay, invite, offer)?);
    let fragment = if dots {
        split_fragment(&encoded)
    } else {
        encoded
    };
    let link = format!("{relay}{VIEWER_PATH}#{fragment}");
    if link.len() > MAX_LINK_BYTES {
        return Err(Error::Limit);
    }
    Ok(link.into())
}

/// Seal the envelope under a fresh secret, for a relay that holds
/// invitations; [`Sealed::link`] makes the short link that opens it.
pub fn seal(relay: &Endpoint, invite: &Invitation, offer: &Offer) -> Result<Sealed> {
    let (secret, boxed) = sealed::seal(&envelope(relay, invite, offer)?)?;
    let secret = SecretBox::new(Box::new(*secret));
    if boxed.len() > MAX_INVITATION {
        return Err(Error::Limit);
    }
    Ok(Sealed {
        id: sealed::id(secret.expose_secret()),
        sealed: boxed,
        secret,
    })
}

/// The credential envelope's JSON. Sensitive: only for a link or a seal.
fn envelope(relay: &Endpoint, invite: &Invitation, offer: &Offer) -> Result<Vec<u8>> {
    if !relay.is_secure() {
        return Err(Error::InvalidInvitation);
    }
    let envelope = Envelope {
        version: 0,
        relay: relay.to_string(),
        share: invite.share,
        grant: invite.grant,
        expires_ms: invite.expires_ms,
        route: offer.route.to_string(),
        identity: URL_SAFE_NO_PAD.encode(offer.identity.to_bytes()),
        bootstrap: URL_SAFE_NO_PAD.encode(offer.bootstrap.expose_secret()),
        capability: URL_SAFE_NO_PAD.encode(invite.capability.expose()),
    };
    Ok(serde_json::to_vec(&envelope)?)
}

/// Resolve the credentials against an independently selected HTTPS relay. The
/// host enforces the actual grant expiry again during admission and reads.
pub fn decode(link: &str, trusted: &Endpoint, now_ms: u64) -> Result<(Invitation, Offer)> {
    if link.len() > MAX_LINK_BYTES {
        return Err(Error::Limit);
    }
    let (landing, fragment) = link.split_once('#').ok_or(Error::InvalidInvitation)?;
    if !trusted.is_secure() || landing != format!("{trusted}{VIEWER_PATH}") {
        return Err(Error::InvalidInvitation);
    }
    let json = URL_SAFE_NO_PAD
        .decode(join_fragment(fragment))
        .map_err(|_| Error::InvalidInvitation)?;
    // Serde diagnostics for untrusted fields can contain attacker-supplied text.
    let envelope: Envelope = serde_json::from_slice(&json).map_err(|_| Error::InvalidInvitation)?;
    if envelope.version != 0 {
        return Err(Error::Version);
    }
    if envelope.relay != trusted.to_string()
        || envelope.share.0.is_nil()
        || envelope.grant.0.is_nil()
    {
        return Err(Error::InvalidInvitation);
    }
    if now_ms >= envelope.expires_ms {
        return Err(Error::Denied);
    }
    let route = RouteId::parse(&envelope.route).ok_or(Error::InvalidInvitation)?;
    let identity = URL_SAFE_NO_PAD
        .decode(envelope.identity)
        .map_err(|_| Error::InvalidInvitation)?;
    let bootstrap = credential(&envelope.bootstrap)?;
    SigningKey::from_slice(&bootstrap).map_err(|_| Error::InvalidInvitation)?;
    Ok((
        Invitation {
            share: envelope.share,
            grant: envelope.grant,
            expires_ms: envelope.expires_ms,
            capability: Capability::from_bytes(credential(&envelope.capability)?),
        },
        Offer {
            route,
            identity: Identity::from_bytes(&identity).map_err(|_| Error::InvalidInvitation)?,
            bootstrap: SecretBox::new(Box::new(bootstrap)),
        },
    ))
}

fn credential(encoded: &str) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    if URL_SAFE_NO_PAD.decode_slice(encoded, &mut bytes).ok() != Some(bytes.len()) {
        return Err(Error::InvalidInvitation);
    }
    Ok(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
