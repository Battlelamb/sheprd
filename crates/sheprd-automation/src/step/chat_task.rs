//! A literal checkout and (optionally) one native conversation. Never expand
//! trigger tokens in a destination or put an attach address in a script.
use super::{Site, Step, Text};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sheprd_chat_protocol::{EndpointId, Transcript};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    pub slug: String,
    pub number: u64,
    pub checks: bool,
    pub reviews: bool,
    pub conflicts: bool,
    pub merged: bool,
}

impl Watch {
    pub fn valid(&self) -> bool {
        self.number > 0
            && self.number <= i32::MAX as u64
            && self.slug.split_once('/').is_some_and(|(owner, name)| {
                [owner, name].iter().all(|part| {
                    !matches!(*part, "" | "." | "..")
                        && part.len() <= 100
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                })
            })
            && (self.checks || self.reviews || self.conflicts || self.merged)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct ChatTask {
    pub cwd: String,
    pub branch: String,
    pub workspace: String,
    pub harness: String,
    pub chat: Option<String>,
    pub watch: Option<Watch>,
    pub prompt: String,
}

fn digest_prefix(bytes: &[u8], count: usize) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(count)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn endpoint_tag(endpoint: &EndpointId) -> String {
    digest_prefix(endpoint.as_str().as_bytes(), 8)
}

impl ChatTask {
    /// Filter terminal labels without attaching to unrelated conversations.
    /// The full key is verified again on the sending socket.
    pub fn matches_endpoint(&self, endpoint: &EndpointId) -> bool {
        self.chat
            .as_ref()
            .is_some_and(|key| key.ends_with(&endpoint_tag(endpoint)))
    }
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

pub(super) fn read(site: Site, table: &mlua::Table) -> mlua::Result<Step> {
    site.only(
        table,
        &[
            "cwd",
            "branch",
            "workspace",
            "harness",
            "chat",
            "watch",
            "prompt",
            "timeout",
            "check",
        ],
    )?;
    let chat = site.optional_text(table, Text::name("chat"))?;
    if chat
        .as_ref()
        .is_some_and(|key| key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Err(site.refuse(crate::Problem::Range {
            field: "chat",
            range: "a host-issued conversation fingerprint",
        }));
    }
    let watch = site
        .optional_text(table, Text::body("watch", 1024))?
        .map(|text| {
            serde_json::from_str::<Watch>(&text)
                .ok()
                .filter(|w| w.valid() && chat.is_some())
                .ok_or_else(|| {
                    site.refuse(crate::Problem::Range {
                        field: "watch",
                        range: "a single PR with selected events and a fixed chat",
                    })
                })
        })
        .transpose()?;
    Ok(Step::ChatTask {
        task: Box::new(ChatTask {
            cwd: site.required_text(table, Text::body("cwd", 4096))?,
            workspace: site.required_text(table, Text::body("workspace", 4096))?,
            branch: site.required_text(table, Text::body("branch", 1024))?,
            harness: site.required_text(table, Text::name("harness"))?,
            prompt: site.required_text(table, Text::body("prompt", 64 * 1024))?,
            chat,
            watch,
        }),
    })
}

impl fmt::Display for ChatTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "chat_task {} in {:?} ({:?}, workspace {:?})",
            self.harness, self.cwd, self.branch, self.workspace
        )?;
        if let Some(chat) = &self.chat {
            write!(f, ", continue chat {chat}")?;
        } else {
            write!(f, ", new chat each run")?;
        }
        if let Some(w) = &self.watch {
            write!(
                f,
                ", watch github.com/{}#{} across pushes, send status when idle on:",
                w.slug, w.number
            )?;
            for (enabled, name) in [
                (w.checks, "check failure or all passed"),
                (w.reviews, "new reviews"),
                (w.conflicts, "conflicts"),
                (w.merged, "merge"),
            ] {
                if enabled {
                    write!(f, " {name},")?;
                }
            }
            write!(f, " stop on merge or close")?;
        }
        Ok(())
    }
}

#[test]
fn bound_identity_changes_with_session_permissions_or_provider() {
    let id = EndpointId::random();
    let mut t = Transcript::new("Codex");
    assert!(chat_key(&id, &t).is_none());
    t.session = Some(sheprd_chat_protocol::SessionInfo {
        id: "synthetic".into(),
        cwd: None,
        title: None,
        continued: None,
        can_steer: false,
    });
    let original = chat_key(&id, &t);
    assert!(original.is_some());
    assert_ne!(original, chat_key(&EndpointId::random(), &t));
    t.auto_accept = true;
    assert_ne!(original, chat_key(&id, &t));
    t.auto_accept = false;
    t.agent = "Claude".into();
    assert_ne!(original, chat_key(&id, &t));
    t.read_only = true;
    assert!(chat_key(&id, &t).is_none());
}
