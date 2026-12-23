//! Whether any bot is set up, a coordinator's home or a phone bot, read now
//! and then on a worker while the Bots section is hidden, so the activity bar offers it once there is one
//! (`sidebar::activity::reveal`).

use crate::SheprdWindow;
use gpui::{Context, Task};
use sheprd_bots::{BotHome, default_bots_root};
use std::time::{Duration, Instant};

/// How often a hidden section looks for its first bot.
const EVERY: Duration = Duration::from_secs(120);

#[derive(Default)]
pub(crate) struct Presence {
    found: bool,
    checked: Option<Instant>,
    task: Option<Task<()>>,
}

impl SheprdWindow {
    /// Whether a bot is set up: a coordinator's home on disk, or a phone
    /// bot the section listed.
    pub(crate) fn bots_present(&self) -> bool {
        self.bots.presence.found || !self.bots.data.bots.is_empty()
    }

    pub(super) fn look_for_bots(&mut self, cx: &mut Context<Self>) {
        let presence = &self.bots.presence;
        if !self.activity_bar_shown()
            || crate::demo::active()
            || presence.found
            || presence.task.is_some()
            || presence.checked.is_some_and(|at| at.elapsed() < EVERY)
        {
            return;
        }
        self.bots.presence.checked = Some(Instant::now());
        let work = cx.background_executor().spawn(async {
            let coordinators = default_bots_root()
                .and_then(|root| BotHome::list_in(&root))
                .is_ok_and(|homes| !homes.is_empty());
            coordinators || phone_bots()
        });
        self.bots.presence.task = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.bots.presence.task = None;
                if found {
                    this.bots.presence.found = true;
                    cx.notify();
                }
            });
        }));
    }
}

/// Whether the phone bots' store holds one, as the section's list reads it.
/// A store not yet written is none, and is not created by looking.
fn phone_bots() -> bool {
    let Ok(dir) = crate::remote::state_dir() else {
        return false;
    };
    if !dir.join("bots-v1").join("data.json").is_file() {
        return false;
    }
    sheprd_remote_control::bots::owner(&dir, sheprd_remote_control::bots::Owner::List)
        .is_ok_and(|view| !view.bots.is_empty())
}
