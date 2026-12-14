//! Bidirectional store-and-forward replication over an authenticated host command.
//!
//! Imported records enter the same journal as local records. Origin/sequence
//! deduplication makes cycles harmless; per-session logical generations keep
//! a replaced file from resurrecting old events. A peer cursor advances only
//! in the transaction that imports its reply. No network or background runtime
//! is owned here: the app supplies its existing authenticated host transport.
mod error;
mod protocol;
pub(crate) mod storage;
pub(crate) mod tags;

#[cfg(test)]
mod tests;

use crate::{Result, Store, StoreWriterHandle};
pub use error::Error;
pub use protocol::{MAX_BYTES, Request, Response, decode, encode, serve, serve_stream};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_RECORDS: usize = 64;
pub(crate) const MAX_EVENTS: usize = 32;
/// The most usage rows one record carries.
pub(crate) const MAX_USAGE: usize = 256;
pub(crate) const BATCH_BYTES: usize = 512 * 1024;
pub const PROTOCOL: u32 = 3;

// Host labels may change; the account before the final @ does not.
fn account(user: &str) -> &str {
    user.rsplit_once('@').map_or(user, |(account, _)| account)
}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    clock: i64,
    replica: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    origin: String,
    sequence: i64,
    version: Stamp,
    generation: Stamp,
    host: crate::Host,
    session: crate::Session,
    events: Vec<crate::Event>,
    /// What the session's model replies used; journals written before
    /// usage was recorded carry none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    usage: Vec<crate::usage::Usage>,
}

impl Record {
    /// This record as every peer accepts it: without NUL in the fields
    /// validation refuses it in. The agent's own session name is cleaned like
    /// free text, as indexing now cleans it; the other identifiers are made
    /// here and never hold NUL. Usage models are left as they are: peers have
    /// always accepted NUL there, so cleaning them would make an older peer's
    /// copy conflict with the echo.
    pub(crate) fn without_nul(mut self) -> Self {
        fn strip(text: &mut String) {
            if text.contains('\0') {
                text.retain(|c| c != '\0');
            }
        }
        let s = &mut self.session;
        strip(&mut s.native_id);
        for text in [
            &mut s.title,
            &mut s.model,
            &mut s.cwd,
            &mut s.branch,
            &mut s.agent_version,
        ]
        .into_iter()
        .flatten()
        {
            strip(text);
        }
        for event in &mut self.events {
            strip(&mut event.text);
            if let Some(tool) = &mut event.tool {
                strip(tool);
            }
        }
        self
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Batch {
    start: i64,
    through: i64,
    more: bool,
    records: Vec<Record>,
}

/// Durable progress for one route. Routes are local; never forwarded to peers.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Peer {
    pub route: String,
    pub replica: String,
    pub received: i64,
    pub sent: i64,
    pub synced_at: Option<i64>,
    pub host_id: Option<String>,
    pub tags_received: i64,
    pub tags_sent: i64,
}

/// One bounded exchange. A new/rebuilt peer first identifies itself; the next
/// call starts at zero. Disconnects and lost replies replay safely.
pub fn exchange(
    store: &mut Store,
    route: &str,
    now: i64,
    transport: impl FnOnce(&[u8]) -> std::result::Result<Vec<u8>, Error>,
) -> Result<bool> {
    let request = store.sync_request(route)?;
    let bytes = encode(&request)?;
    let reply: Response = decode(&transport(&bytes)?)?;
    store.sync_complete(route, &request, reply, now)
}

/// One bounded exchange that builds the outgoing request on a read-only
/// `reader`, runs the potentially slow `transport` with no SQLite locks held,
/// and commits the reply on `writer`'s low-priority lane.
pub fn exchange_with_writer(
    reader: &Store,
    writer: &StoreWriterHandle,
    route: &str,
    now: i64,
    transport: impl FnOnce(&[u8]) -> std::result::Result<Vec<u8>, Error>,
) -> Result<bool> {
    let request = reader.sync_request(route)?;
    let bytes = encode(&request)?;
    let reply: Response = decode(&transport(&bytes)?)?;
    let route = route.to_owned();
    writer.write_low(move |store| store.sync_complete(&route, &request, reply, now))
}
