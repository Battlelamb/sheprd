//! Which sections the bar draws an icon for. A new install opens on
//! Workspaces alone, and each other icon joins the bar once its section
//! has something to show: Overview once there is an agent, Memory once a
//! repository holds an entry, Bots once a bot is set up,
//! Pull requests and Issues once a project's remote is on a forge or the
//! list holds one, Security
//! once a repository has an alert or report, Automations once a host has a
//! script or a run, Ports once the user serves one, Usage once a plan shows
//! numbers, Traces once an agent session is indexed, and Library once
//! anything was shared. A section the user ever opened keeps its icon, as
//! does the one on show, so nothing they use moves away when it empties.
//!
//! This only decides the icons. Whether a section exists at all, which the
//! palette, links, `sheprd ui panel`, and the background reads that fill it
//! go by, stays `activity_panel_listed`, so a hidden icon still fills up and
//! comes back.

use super::ActivityPanel;
use crate::SheprdWindow;
use gpui::App;

/// What the bar learned about the window once per draw, so each icon's
/// test is cheap.
pub(in crate::sidebar) struct Reveal {
    agents: bool,
    /// Whether the orchestrator views list a pull request, and an issue.
    items: (bool, bool),
}

impl SheprdWindow {
    pub(in crate::sidebar) fn activity_reveal(&self, cx: &App) -> Reveal {
        let mut items = (false, false);
        for (_, view) in self.orchestrator_views() {
            for (_, listed, _) in view.read(cx).listed() {
                for item in listed {
                    if item.pull_request.is_some() {
                        items.0 = true;
                    } else {
                        items.1 = true;
                    }
                }
            }
        }
        Reveal {
            agents: self.overview_working() > 0
                || self.overview_needing() > 0
                || !self.panel_agents().is_empty(),
            items,
        }
    }

    /// Whether the bar draws `panel`'s icon: the section exists, and it is
    /// on show, was opened before, or has something to show.
    pub(in crate::sidebar) fn activity_panel_in_bar(
        &self,
        panel: ActivityPanel,
        reveal: &Reveal,
        cx: &App,
    ) -> bool {
        self.activity_panel_listed(panel)
            && (panel == self.activity_panel()
                || self.activity.last_opened().contains_key(&panel)
                || self.activity_panel_has_content(panel, reveal, cx))
    }

    fn activity_panel_has_content(&self, panel: ActivityPanel, reveal: &Reveal, cx: &App) -> bool {
        match panel {
            ActivityPanel::Workspaces => true,
            ActivityPanel::Overview => reveal.agents,
            ActivityPanel::Memory => self.memory_has_entries(),
            ActivityPanel::Bots => self.bots_present(),
            ActivityPanel::PullRequests => self.activity.forge_listed || reveal.items.0,
            ActivityPanel::Issues => self.activity.forge_listed || reveal.items.1,
            // Listed only while a project uses Beads (`activity_panel_listed`).
            ActivityPanel::Tasks => true,
            ActivityPanel::Security => self
                .security
                .repos()
                .iter()
                .any(|repo| !repo.open().is_empty() || !repo.reported().is_empty()),
            ActivityPanel::Automations => self
                .automations
                .hosts
                .iter()
                .filter_map(|host| host.status())
                .any(|status| !status.scripts.is_empty() || !status.runs.is_empty()),
            // With the count off nothing scans while the section is hidden,
            // so the icon cannot wait for a server; it stays.
            ActivityPanel::Ports => {
                !self.config.sidebar_style.ports_count
                    || self
                        .local_ports
                        .serving_with(|pid| self.local_port_owner(pid).is_some())
                        .is_some_and(|serving| serving > 0)
            }
            // Any enabled host's saved readings, as the section shows them.
            ActivityPanel::Usage => self
                .endpoints
                .iter()
                .filter(|endpoint| endpoint.enabled)
                .filter_map(|endpoint| crate::usage::Host::of(&endpoint.connection.target))
                .any(|host| {
                    self.usage
                        .entry(&host)
                        .is_some_and(|entry| !entry.tabs(&self.config.usage).is_empty())
                }),
            ActivityPanel::Traces => matches!(
                &self.traces.status,
                crate::traces::service::Status::Ready(snapshot) if !snapshot.sessions.is_empty()
            ),
            ActivityPanel::Library => cx
                .try_global::<crate::library::service::Service>()
                .is_some_and(|service| service.generation().0 > 0),
        }
    }
}
