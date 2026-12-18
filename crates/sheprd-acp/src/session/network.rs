//! An agent may exhaust its own retries while the laptop is waking. Keep
//! the logical turn open across attempts, with only one RPC in flight.
use std::time::{Duration, Instant};

use acp::v1 as wire;
use sheprd_chat_protocol::NoticeLevel;

use super::{Pending, Session, Update};

const ATTEMPTS: u32 = 12;
const CHECK_FIRST: &str = "The network interrupted this turn. Continue the previous request \
    from where you stopped. Check what already completed before taking further action. \
    Do not repeat completed actions. If you cannot verify whether an action succeeded, \
    ask before repeating it.";

fn instruction(context: &str) -> wire::ContentBlock {
    wire::ContentBlock::Text(wire::TextContent::new(format!("{CHECK_FIRST} {context}")))
}

pub(crate) fn disconnected(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "temporary failure in name resolution",
        "temporary failure in name lookup",
        "failed to lookup address information",
        "nodename nor servname provided",
        "dns error",
        "temporary name resolution failure",
        "temporary network resolution failure",
        "temporary failure resolving",
        "dns resolution failed",
        "eai_again",
        "getaddrinfo enotfound",
        "could not resolve host",
        "network is unreachable",
        "network is down",
        "enetunreach",
        "the internet connection appears to be offline",
        "connection failed: error sending request",
        "stream disconnected before completion: error sending request",
    ]
    .iter()
    .any(|reason| message.contains(reason))
}

fn retryable(error: &wire::Error, codex: bool) -> bool {
    if !matches!(
        error.code,
        wire::ErrorCode::InternalError | wire::ErrorCode::Other(_)
    ) {
        return false;
    }
    if let Some(data) = &error.data {
        if data["sheprd_codex_limit"] == true {
            return false;
        }
        if codex && let Some(network) = data["sheprd_network"].as_bool() {
            return network;
        }
        if data
            .as_str()
            .or_else(|| data["additionalDetails"].as_str())
            .is_some_and(disconnected)
        {
            return true;
        }
    }
    disconnected(&error.message)
}

#[derive(Default)]
pub(super) struct Recovery {
    request: Option<wire::PromptRequest>,
    continuing: bool,
    attempts: u32,
    deadline: Option<Instant>,
}

impl Recovery {
    pub(super) fn start(&mut self, request: wire::PromptRequest) {
        self.request = Some(request);
    }

    /// Once there is evidence of work, never replay the original instruction
    /// or its attachments. Continue in the same conversation instead.
    pub(super) fn progressed(&mut self) {
        if !self.continuing
            && let Some(request) = &mut self.request
        {
            self.continuing = true;
            request.prompt = vec![instruction("If the request is missing, ask for it.")];
            request.meta = None;
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(super) fn clear(&mut self) -> bool {
        std::mem::take(self).deadline.is_some()
    }
}

impl<R: FnMut(Update)> Session<R> {
    // No RPC is in flight during backoff, so no cancel reply will arrive.
    pub(super) fn cancel_network_wait(&mut self) -> bool {
        if self.recovery.clear()
            && let Some(id) = self.turn
        {
            self.turn_ended(
                id,
                crate::harness::out::to_value(&wire::PromptResponse::new(
                    wire::StopReason::Cancelled,
                )),
            );
            return true;
        }
        false
    }

    pub(super) fn wait_for_network(&mut self, error: &wire::Error) -> bool {
        let recovery = &mut self.recovery;
        if recovery.request.is_none()
            || recovery.attempts >= ATTEMPTS
            || !retryable(
                error,
                self.config.harness == Some(sheprd_chat_protocol::Agent::Codex),
            )
        {
            return false;
        }
        let seconds = (2 << recovery.attempts).min(60);
        recovery.attempts += 1;
        recovery.deadline = Some(Instant::now() + Duration::from_secs(seconds));
        let attempt = recovery.attempts;
        self.turn_ended_steering();
        let notice = self.projector.notice(NoticeLevel::Info,
            format!("Network unavailable. Retrying in {seconds}s ({attempt}/{ATTEMPTS}). Press Stop to cancel."));
        self.emit(notice);
        true
    }

    pub(super) fn retry_network(&mut self, now: Instant) {
        if self.recovery.deadline.is_none_or(|at| now < at) {
            return;
        }
        self.recovery.deadline = None;
        let Some(mut request) = self.recovery.request.take() else {
            return;
        };
        // A stream can drop after an action but before its first update.
        // The stored request retains this guard across subsequent attempts.
        if !self.recovery.continuing && self.recovery.attempts == 1 {
            request.prompt.insert(
                0,
                instruction("The original request follows for reference."),
            );
        }
        if self.request("session/prompt", &request, Pending::Prompt) {
            self.turn = Some(self.next_request);
            self.recovery.request = Some(request);
            self.watchdog.start(now);
        }
    }
}
