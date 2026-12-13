//! An approved conversation is identified identically by the planner,
//! the sending socket and the chat accepting the command. Keep the hash
//! format stable for tasks that were approved before a host upgrade.
use crate::{EndpointId, Transcript};
use sha2::{Digest, Sha256};

fn digest_prefix(bytes: &[u8], count: usize) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(count)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn endpoint_tag(endpoint: &EndpointId) -> String {
    digest_prefix(endpoint.as_str().as_bytes(), 8)
}

pub fn chat_key(endpoint: &EndpointId, transcript: &Transcript) -> Option<String> {
    let session = &transcript.session.as_ref()?.id;
    if session.is_empty() || transcript.read_only || transcript.delegation.is_some() {
        return None;
    }
    let fields = (
        endpoint.as_str(),
        session,
        &transcript.session.as_ref()?.cwd,
        &transcript.agent,
        transcript.auto_accept,
        transcript.modes.as_ref().map(|m| &m.current),
    );
    let digest = digest_prefix(&serde_json::to_vec(&fields).ok()?, 24);
    Some(format!("{digest}{}", endpoint_tag(endpoint)))
}
