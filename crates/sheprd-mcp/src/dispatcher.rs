//! Transport-independent MCP JSON-RPC 2.0 session dispatcher.
//!
//! Used by transports other than stdio (such as Streamable HTTP) so they
//! share the exact protocol lifecycle, validation, and size bounds as
//! [`crate::serve`].

use crate::{
    Handler, MAX_MESSAGE, ServerInfo,
    jsonrpc::{self, Failure, INVALID_REQUEST, Incoming},
    session::Session,
};
use serde_json::Value;

/// One MCP session that decodes JSON-RPC 2.0 payloads and answers requests.
pub struct Dispatcher {
    session: Session,
    max_message: usize,
}

impl Dispatcher {
    /// Creates a dispatcher bounded by [`MAX_MESSAGE`].
    pub fn new(info: ServerInfo) -> Self {
        Self::with_limit(info, MAX_MESSAGE)
    }

    /// Creates a dispatcher bounded by `max_message` (at least [`MAX_MESSAGE`]).
    pub fn with_limit(info: ServerInfo, max_message: usize) -> Self {
        let limit = max_message.max(MAX_MESSAGE);
        Self {
            session: Session::with_limit(info, limit),
            max_message: limit,
        }
    }

    /// Whether the session has completed `initialize`.
    pub fn initialized(&self) -> bool {
        self.session.initialized()
    }

    /// Processes one JSON-RPC 2.0 message.
    ///
    /// Returns `Some(response)` for requests and protocol errors, or `None` for
    /// valid notifications and client responses that require no reply.
    pub fn handle_bytes(&mut self, bytes: &[u8], handler: &mut impl Handler) -> Option<Value> {
        if bytes.len() > self.max_message {
            let failure = Failure::new(
                INVALID_REQUEST,
                format!("A message exceeds {} bytes", self.max_message),
            );
            return Some(jsonrpc::error(None, &failure));
        }
        match jsonrpc::decode(bytes) {
            Ok(Incoming::Request(request)) => Some(self.session.answer(request, handler)),
            Ok(Incoming::Notification { .. } | Incoming::Response) => None,
            Err(refusal) => Some(Value::from(&refusal)),
        }
    }
}
