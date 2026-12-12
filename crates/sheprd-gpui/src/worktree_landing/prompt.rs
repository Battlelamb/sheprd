//! A new worktree's chat asked its first prompt from the dialog. The prompt
//! rides as the chat's brief, as `sheprd chat new --prompt` sends one: a
//! private file `sheprd-acp` reads, then deletes, written off the UI thread
//! and copied to the host first when the chat runs on another one. A
//! terminal agent takes its prompt as text instead, once it is ready.

use super::Landing;
use crate::i18n::Localize as _;
use crate::{
    SheprdWindow,
    chat::brief::{Brief, stage},
    menu::worktree_backend::Backend,
    teleport::Host,
};
use gpui::{AppContext as _, Context, Task, Window};
use sheprd_chat_protocol::Agent;
use sheprd_client::ConnectTarget;
use std::{path::PathBuf, sync::atomic::AtomicBool};

/// Writes `prompt` as a brief a chat on `target` can read. Blocking work
/// runs on the background executor.
fn write_brief(
    prompt: String,
    target: ConnectTarget,
    cx: &mut Context<SheprdWindow>,
) -> Task<Result<Brief, crate::chat::brief::Error>> {
    cx.background_executor().spawn(async move {
        let brief = Brief::write(&prompt, None)?;
        if !target.is_remote() {
            return Ok(brief);
        }
        let copied = stage(&brief, &target, &AtomicBool::new(false));
        if copied.is_err() {
            brief.discard();
        }
        copied
    })
}

/// Where a kept checkout lands, for [`SheprdWindow::land_kept_prompted`].
pub(crate) struct Kept {
    pub(crate) backend: Option<Backend>,
    pub(crate) label: Option<String>,
    pub(crate) checkout: PathBuf,
    pub(crate) background: Option<crate::browser::Scope>,
    /// The device the checkout was made on, and its route then: the chat
    /// starts there, whatever device is selected once its brief is written.
    pub(crate) endpoint: String,
    pub(crate) target: ConnectTarget,
}

impl SheprdWindow {
    /// Says the new chat starts without the prompt its brief could not carry.
    fn prompt_lost(&mut self, error: &crate::chat::brief::Error, cx: &mut Context<Self>) {
        tracing::warn!(%error, "The new worktree's chat starts without its prompt");
        self.local_error = Some(crate::i18n::fl!(
            "worktree-landing-prompt-failed",
            // Brief errors have no localized text yet; the finder shows
            // the same English reason.
            error = error.to_string()
        ));
        cx.notify();
    }

    /// The chat a Herdr 1 checkout lands in, started in `pane` with
    /// `prompt` as its brief once the brief is written.
    pub(super) fn land_prompted_chat(
        &mut self,
        host: Host,
        pane: &str,
        agent: Agent,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let device = &self.endpoints[self.selected_endpoint];
        let (endpoint, target) = (device.id.clone(), device.connection.target.clone());
        let written = write_brief(prompt, target.clone(), cx);
        let pane = pane.to_owned();
        cx.spawn(async move |this, cx| {
            let brief = written.await;
            let kept = brief.as_ref().ok().cloned();
            let landed = this.update(cx, |this, cx| {
                // The pane is on the device the checkout was made on, which
                // another may have replaced while the brief was written.
                if !this.select_worktree_host(&endpoint, &target, cx) {
                    this.local_error = Some(crate::Error::StaleWorkspace.localize());
                    return false;
                }
                match brief {
                    Ok(brief) => this.chats.brief = Some(brief),
                    // The chat still starts; only its prompt is lost.
                    Err(error) => this.prompt_lost(&error, cx),
                }
                this.land_chat(host, &pane, agent, cx);
                this.chats.brief = None;
                true
            });
            if !matches!(landed, Ok(true))
                && let Some(kept) = kept
            {
                cx.background_spawn(async move { kept.discard() }).detach();
            }
        })
        .detach();
    }

    /// Lands a kept checkout whose `chosen` agent is asked `prompt` first:
    /// a terminal agent takes it as text once ready, a chat as its brief.
    pub(crate) fn land_kept_prompted(
        &mut self,
        chosen: Landing,
        prompt: String,
        kept: Kept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Landing::Chat(_) = chosen else {
            // A Herdr 2 agent is typed into a shell by `sheprd_remote::work`,
            // which sends the prompt once the agent says it is ready. The
            // dialog offers no prompt for another backend's agent.
            if let Some(backend) = kept.backend.filter(|backend| *backend != Backend::CORE) {
                self.land_worktree_backend(
                    backend,
                    Some(chosen),
                    kept.label,
                    kept.checkout,
                    kept.background,
                    window,
                    cx,
                );
                return;
            }
            return self.land_kept_asking(
                Some(chosen),
                kept.label,
                kept.checkout,
                Some(prompt),
                window,
                cx,
            );
        };
        let written = write_brief(prompt, kept.target.clone(), cx);
        cx.spawn_in(window, async move |this, cx| {
            let brief = written.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // A checkout landing in front lands on the device it was made
                // on, which another may have replaced while the brief was
                // written; one in the background names its own.
                if kept.background.is_none()
                    && !this.select_worktree_host(&kept.endpoint, &kept.target, cx)
                {
                    this.local_error = Some(crate::Error::StaleWorkspace.localize());
                    if let Ok(brief) = brief {
                        cx.background_spawn(async move { brief.discard() }).detach();
                    }
                    return;
                }
                let brief = match brief {
                    Ok(brief) => Some(brief),
                    Err(error) => {
                        this.prompt_lost(&error, cx);
                        None
                    }
                };
                this.chats.brief.clone_from(&brief);
                let started = match kept.backend {
                    Some(backend) => this.land_worktree_backend(
                        backend,
                        Some(chosen),
                        kept.label,
                        kept.checkout,
                        kept.background,
                        window,
                        cx,
                    ),
                    None => {
                        this.land_kept(Some(chosen), kept.label, kept.checkout, window, cx);
                        true
                    }
                };
                this.chats.brief = None;
                if !started && let Some(brief) = brief {
                    cx.background_spawn(async move { brief.discard() }).detach();
                }
            });
        })
        .detach();
    }
}
