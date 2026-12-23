//! `vm_wait`: for the screen to settle, and first for a person to finish.

use super::{
    AgentRequest, BrokerMcpHandler, BrokerTransport, Duration, ErrorCode, FrameReply, Instant, Map,
    ToolResult, Value, json, picture, thread, tools,
};

const POLL_INTERVAL: Duration = Duration::from_millis(250);

impl<T: BrokerTransport> BrokerMcpHandler<T> {
    pub(super) fn tool_wait(&mut self, args: &Map<String, Value>) -> Result<ToolResult, String> {
        let name = tools::req_str(args, "name", tools::MAX_NAME_LEN)?.to_owned();
        let timeout_secs =
            tools::opt_u64(args, "timeout_seconds", 1, tools::MAX_WAIT_TIMEOUT_SECS)?
                .unwrap_or(tools::DEFAULT_WAIT_TIMEOUT_SECS);
        let deadline = Instant::now() + Duration::from_secs(timeout_secs);
        let mut previous_hash: Option<String> = None;
        let mut settled = false;
        let mut paused;
        loop {
            let request = AgentRequest::Frame {
                width: 320,
                quality: 30,
                since: previous_hash.clone(),
            };
            match self.guest_request(&name, request) {
                Ok(payload) => {
                    paused = false;
                    let frame: FrameReply = sheprd_machine_protocol::parse_value(payload)
                        .map_err(|error| error.to_string())?;
                    if previous_hash.as_deref() == Some(frame.hash.as_str()) {
                        settled = true;
                        break;
                    }
                    previous_hash = Some(frame.hash);
                }
                // Each refused try also tells the broker this agent still waits.
                Err(error) if error.to_wire().0 == ErrorCode::Paused => {
                    paused = true;
                    previous_hash = None;
                }
                Err(error) => return Err(error.to_string()),
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            thread::sleep(POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
        }
        let text = if settled {
            format!("Screen of '{name}' settled")
        } else if paused {
            format!(
                "A person is still using '{name}' after {timeout_secs}s. Call vm_wait again; your lease is kept"
            )
        } else {
            format!("Timed out after {timeout_secs}s waiting for '{name}' to settle")
        };
        Ok(ToolResult::structured(
            text,
            picture::json_object(json!({
                "name": name,
                "settled": settled,
                "paused": paused,
                "hash": previous_hash,
            })),
        ))
    }
}
