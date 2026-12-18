//! The agent started its conversation over in place, as Claude Code does on
//! `/clear`: the transcript says so, the context meter empties, the agent is
//! told Sheprd's notes again, and the session it continues in becomes the
//! one a resume opens.

use acp::v1 as wire;
use serde_json::Value;
use sheprd_chat_protocol::{Change, NoticeLevel, SessionInfo, Usage};

use super::{Session, Update};
use crate::harness::reset::Reset;

impl<R: FnMut(Update)> Session<R> {
    pub(super) fn conversation_reset(&mut self, params: Value) {
        let Ok(reset) = serde_json::from_value::<Reset>(params) else {
            return;
        };
        if self
            .acp_session
            .as_ref()
            .is_none_or(|ours| *ours.0 != *reset.session_id)
        {
            return;
        }
        if let Some(new) = reset.new_session_id {
            self.replace_session(new);
        }
        self.context.forgot();
        self.dismiss_failover();
        self.inbox = super::inbox::Local::default();
        self.emit(Change::Inbox {
            state: self
                .transcript
                .inbox
                .unwrap_or_default()
                .reset(uuid::Uuid::new_v4(), 0),
        });
        if let Some(usage) = self.transcript.usage.clone() {
            self.emit(Change::Usage {
                usage: Some(Usage { used: 0, ..usage }),
            });
        }
        let text = format!(
            "Context cleared: {} no longer sees the conversation above.",
            self.config.agent
        );
        let notice = self.projector.notice(NoticeLevel::Info, text);
        self.emit(notice);
        // Never send a continuation into a cleared conversation.
        self.cancel_network_wait();
    }

    /// The agent continues in session `new` from now: what it sends names
    /// it, and the chat keeps and resumes it rather than the one it left.
    fn replace_session(&mut self, new: String) {
        self.acp_session = Some(wire::SessionId::new(new.as_str()));
        self.open_history(&new, false);
        (self.report)(Update::Opened(new.clone()));
        self.keep_opened(&new);
        if let Some(session) = self.transcript.session.clone() {
            self.emit(Change::Session {
                session: Some(SessionInfo { id: new, ..session }),
            });
        }
    }
}
