//! Vault sync routes (`crate::vault_sync`): members post sealed updates,
//! and a recipient pulls and acknowledges what waits for it. Bodies are
//! sealed, but are still never logged; one that does not parse is
//! refused without saying why. `POST /api/v2/vault/lease` lends a
//! short-lived access token for an entry whose refresh token this daemon
//! owns (`crate::vault_sync::lease`); the token is never logged.

use super::{ApiError, Device, Shared};
use crate::control::{DeviceId, fleet::MemberId};
use crate::{
    control::vault::{
        lease::{LeaseGrant, LeaseRequest},
        sync::{
            MAX_QUERY_BODY, MAX_SYNC_BODY, SyncAck, SyncAckReply, SyncPullQuery, SyncPullReply,
            SyncPush, SyncPushReply, member, sender_seqs,
        },
    },
    vault_sync::{Members, lease::LeaseError},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::post,
};
use serde::{Deserialize, de::DeserializeOwned};

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/api/v2/vault/sync",
            post(push).layer(DefaultBodyLimit::max(MAX_SYNC_BODY)),
        )
        .route(
            "/api/v2/vault/sync/pull",
            post(pull).layer(DefaultBodyLimit::max(MAX_QUERY_BODY)),
        )
        .route(
            "/api/v2/vault/sync/ack",
            post(ack).layer(DefaultBodyLimit::max(MAX_QUERY_BODY)),
        )
        .route(
            "/api/v2/vault/lease",
            post(lease).layer(DefaultBodyLimit::max(MAX_QUERY_BODY)),
        )
}

async fn push(
    State(state): State<Shared>,
    device: Device,
    body: Bytes,
) -> Result<Json<SyncPushReply>, ApiError> {
    let SyncPush { envelopes } = parse(&body)?;
    drop(body);
    if !(1..=crate::control::vault::sync::MAX_SYNC_ENVELOPES).contains(&envelopes.len()) {
        return Err(ApiError::Invalid("send between 1 and 64 envelopes"));
    }
    let reply = blocking(move || {
        // A forged sender could occupy another writer's sequence before
        // the real update arrives. Check the whole batch before storing it.
        let sender = caller_member(&state, &device.0).ok_or(crate::auth::Error::UnknownDevice)?;
        for envelope in &envelopes {
            if envelope.sender().map_err(crate::vault_sync::Error::from)? != sender {
                return Err(ApiError::from(crate::auth::Error::UnknownDevice));
            }
        }
        let members = members(&state).ok_or(crate::auth::Error::UnknownDevice)?;
        state
            .vault_sync
            .push(envelopes, Some(&members), now_secs())
            .map_err(ApiError::from)
    })
    .await??;
    Ok(Json(reply))
}

async fn pull(
    State(state): State<Shared>,
    device: Device,
    body: Bytes,
) -> Result<Json<SyncPullReply>, ApiError> {
    let query: SyncPullQuery = parse(&body)?;
    let recipient = member(&query.recipient).map_err(crate::vault_sync::Error::from)?;
    let after = sender_seqs(&query.after_seq).map_err(crate::vault_sync::Error::from)?;
    let reply = blocking(move || {
        let members = mailbox_members(&state, &device.0, recipient)?;
        state
            .vault_sync
            .pull(&recipient, &after, Some(&members), now_secs())
            .map_err(ApiError::from)
    })
    .await??;
    Ok(Json(reply))
}

async fn ack(
    State(state): State<Shared>,
    device: Device,
    body: Bytes,
) -> Result<Json<SyncAckReply>, ApiError> {
    let query: SyncAck = parse(&body)?;
    let recipient = member(&query.recipient).map_err(crate::vault_sync::Error::from)?;
    let through = sender_seqs(&query.through_seq).map_err(crate::vault_sync::Error::from)?;
    let freed = blocking(move || {
        let members = mailbox_members(&state, &device.0, recipient)?;
        state
            .vault_sync
            .ack(&recipient, &through, Some(&members))
            .map_err(ApiError::from)
    })
    .await??;
    Ok(Json(SyncAckReply { freed }))
}

/// The optional member id can only confirm the paired device's identity.
#[derive(Deserialize)]
struct LeaseQuery {
    #[serde(flatten)]
    request: LeaseRequest,
    #[serde(default)]
    member: Option<String>,
}

async fn lease(
    State(state): State<Shared>,
    device: Device,
    body: Bytes,
) -> Result<Json<LeaseGrant>, Refused> {
    let LeaseQuery {
        request,
        member: claimed,
    } = parse(&body)?;
    if !request.valid() {
        return Err(LeaseError::Invalid.into());
    }
    let claimed = claimed
        .map(|text| member(&text))
        .transpose()
        .map_err(|_| LeaseError::Invalid)?;
    let grant = blocking(move || {
        let requester = caller_member(&state, &device.0).ok_or(LeaseError::Forbidden)?;
        if claimed.is_some_and(|id| id != requester) {
            return Err(LeaseError::Forbidden);
        }
        let members = members(&state);
        state.vault_sync.lease().lease(
            &request.entry_id,
            request.rejected_token_id,
            Some(&requester),
            members.as_ref(),
            now_secs(),
        )
    })
    .await??;
    Ok(Json(grant))
}

/// Why a lease went unanswered: a request the API refuses, or the broker's
/// refusal, in the shape every API error has.
enum Refused {
    Api(ApiError),
    Lease(LeaseError),
}

impl From<ApiError> for Refused {
    fn from(error: ApiError) -> Self {
        Self::Api(error)
    }
}

impl From<LeaseError> for Refused {
    fn from(error: LeaseError) -> Self {
        Self::Lease(error)
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let error = match self {
            Self::Api(error) => return error.into_response(),
            Self::Lease(error) => error,
        };
        let status = match error {
            LeaseError::Invalid => StatusCode::BAD_REQUEST,
            LeaseError::Forbidden => StatusCode::FORBIDDEN,
            LeaseError::NotOwner => StatusCode::NOT_FOUND,
            LeaseError::Busy => StatusCode::TOO_MANY_REQUESTS,
            LeaseError::Refresh => StatusCode::BAD_GATEWAY,
        };
        (
            status,
            Json(serde_json::json!({ "error": error.to_string() })),
        )
            .into_response()
    }
}

/// Match both relay keys from the pairing to the same live member.
fn caller_member(state: &Shared, device: &DeviceId) -> Option<MemberId> {
    let relay = state.auth().devices().get(device)?.relay.clone()?;
    let dial = relay.dial_key()?;
    let tunnel = relay.tunnel_key()?;
    let inner = state.fleet.as_ref()?.inner();
    inner
        .log
        .as_ref()?
        .state()
        .members
        .iter()
        .find_map(|(&id, member)| {
            (member.bundle.dial == dial && member.bundle.tunnel == tunnel).then_some(id)
        })
}

fn mailbox_members(
    state: &Shared,
    device: &DeviceId,
    recipient: MemberId,
) -> Result<Members, ApiError> {
    if caller_member(state, device) != Some(recipient) {
        return Err(crate::auth::Error::UnknownDevice.into());
    }
    members(state)
        .filter(|members| members.live.contains(&recipient))
        .ok_or_else(|| crate::auth::Error::UnknownDevice.into())
}

/// Who the fleet lists, when this computer is in one.
fn members(state: &Shared) -> Option<Members> {
    let fleet = state.fleet.as_ref()?;
    let inner = fleet.inner();
    inner.log.as_ref().map(|log| Members::of(log.state()))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::Invalid("the request was interrupted"))
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|_| ApiError::Invalid("that is not a vault sync request"))
}
