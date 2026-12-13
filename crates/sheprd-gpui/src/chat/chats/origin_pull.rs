//! A chat that starts in a checkout made for a pull request lists that pull
//! request at once, ready for when the rail opens.

use super::{Chats, Target};
use crate::i18n::Localize;
use sheprd_chat_protocol::{Command, PullRequest};

impl Chats {
    /// Asks each attached chat whose list is still empty to list the pull
    /// request its checkout was made for, as `origin` gives it for the
    /// chat's target and the folder its session reports, if it does yet: once
    /// per stream, so a chat that took it, or refused it, is not asked again
    /// each tick. Whether any chat was asked.
    pub(crate) fn list_origin_pulls(
        &mut self,
        origin: impl Fn(&Target, Option<&str>) -> Option<String>,
    ) -> bool {
        let mut asked = false;
        for pane in &mut self.panes {
            let transcript = pane.session.transcript();
            if !pane.attached() || transcript.read_only || !transcript.pull_requests.is_empty() {
                continue;
            }
            let cwd = transcript
                .session
                .as_ref()
                .and_then(|session| session.cwd.as_deref());
            let Some(pull) = origin(&pane.target, cwd).and_then(|url| PullRequest::parse(&url))
            else {
                continue;
            };
            let Some(cursor) = pane.session.since() else {
                continue;
            };
            if !self.origin_pulls.insert(cursor.epoch) {
                continue;
            }
            pane.error = pane
                .send(Command::AddPullRequest { url: pull.url })
                .err()
                .map(|error| error.localize());
            asked = true;
        }
        asked
    }
}
