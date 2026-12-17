//! Tab-strip lock badges: queries `LockTable` for each Herdr 1 or Herdr 2
//! terminal tab and builds its clickable [`LockBadge`] + hover tooltip.
// i18n: migrated

use crate::{
    SheprdWindow,
    browser::{Location, Tab},
    control::server::locks::{engine::LockTable, ui::TabLockSummary},
    i18n::fl,
    menu::lock_inspect::{LockInspectTarget, format_duration_short},
    tab_layout::LockBadge,
};
use gpui::{App, Context, SharedString};
use sheprd_client::protocol::ClientShellSnapshot;
use std::time::Instant;

fn herdr_tab_panes(snapshot: &ClientShellSnapshot, tab_id: &str) -> Vec<String> {
    snapshot
        .panes
        .iter()
        .filter(|pane| pane.tab_id == tab_id)
        .map(|pane| pane.pane_id.clone())
        .collect()
}

fn core_tab_terminals(view: &SheprdWindow, tab: &Tab) -> Vec<String> {
    // The lock inspector controls local leases. An SSH core can reuse the
    // very same terminal IDs, but it has its own control socket and leases.
    if !tab.scope.is_local() {
        return Vec::new();
    }
    let mut terminals = Vec::new();
    if let Some((panes, _)) = view.core_terminals.tab_layout(tab.id) {
        for terminal in panes.terminals() {
            let id = terminal.as_str().to_owned();
            if !terminals.contains(&id) {
                terminals.push(id);
            }
        }
    }
    if let Some(Location::CoreTerminal { panes, .. }) = &tab.location {
        for terminal in panes.terminals() {
            let id = terminal.as_str().to_owned();
            if !terminals.contains(&id) {
                terminals.push(id);
            }
        }
    }
    terminals
}

pub(crate) fn format_lock_tooltip(summary: &TabLockSummary) -> SharedString {
    let mut lines = Vec::new();
    if !summary.waiting.is_empty() {
        lines.push(fl!("locks-tooltip-waiting-header"));
        for waiter in summary.waiting.iter().take(4) {
            let blockers = waiter
                .blocked_by
                .iter()
                .map(|b| b.display_name())
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(fl!(
                "locks-tooltip-wait-line",
                paths = waiter.paths.join(", "),
                blockers = blockers
            ));
        }
    }
    if !summary.held.is_empty() {
        lines.push(fl!(
            "locks-tooltip-holding-header",
            count = summary.held.len()
        ));
        for entry in summary.held.iter().take(6) {
            let ttl = format_duration_short(entry.remaining_seconds);
            lines.push(fl!(
                "locks-tooltip-lock-line",
                path = entry.path.as_str(),
                provenance = entry.provenance.name(),
                ttl = ttl
            ));
        }
    }
    lines.push(fl!("locks-tooltip-click-hint"));
    lines.join("\n").into()
}

impl SheprdWindow {
    fn selected_herdr_daemon(&self) -> Option<String> {
        self.endpoints
            .get(self.selected_endpoint)
            .and_then(|endpoint| endpoint.connection.target.socket_path().ok())
            .and_then(|path| path.to_str().map(str::to_owned))
    }

    /// Whether a Herdr 1 tab holds or is waiting on any active file lock.
    pub(super) fn herdr_tab_has_locks(
        &self,
        snapshot: &ClientShellSnapshot,
        tab_id: &str,
        cx: &App,
    ) -> bool {
        let Some(table) = cx.try_global::<LockTable>() else {
            return false;
        };
        let Some(daemon) = self.selected_herdr_daemon() else {
            return false;
        };
        let panes = herdr_tab_panes(snapshot, tab_id);
        let pane_refs: Vec<&str> = panes.iter().map(String::as_str).collect();
        !table
            .tab_summary(Some(&daemon), &pane_refs, &[], Instant::now())
            .is_empty()
    }

    /// Builds the interactive lock badge for a Herdr 1 tab, if it holds or waits on locks.
    pub(super) fn herdr_tab_lock_badge(
        &self,
        snapshot: &ClientShellSnapshot,
        tab_id: &str,
        tab_label: &str,
        cx: &mut Context<Self>,
    ) -> Option<LockBadge> {
        let table = cx.try_global::<LockTable>()?;
        let daemon = self.selected_herdr_daemon()?;
        let panes = herdr_tab_panes(snapshot, tab_id);
        let pane_refs: Vec<&str> = panes.iter().map(String::as_str).collect();
        let summary = table.tab_summary(Some(&daemon), &pane_refs, &[], Instant::now());
        if summary.is_empty() {
            return None;
        }
        let waiting = summary.is_waiting();
        let tooltip = format_lock_tooltip(&summary);
        let target = LockInspectTarget {
            tab_label: tab_label.to_owned(),
            daemon: Some(daemon),
            panes,
            terminals: Vec::new(),
        };
        Some(LockBadge {
            waiting,
            tooltip,
            on_click: Box::new(cx.listener(move |this, _, window, cx| {
                this.open_lock_inspect(target.clone(), window, cx);
            })),
        })
    }

    /// Whether a Herdr 2 (core terminal) tab holds or is waiting on any active file lock.
    pub(crate) fn core_tab_has_locks(&self, tab: &Tab, cx: &App) -> bool {
        let Some(table) = cx.try_global::<LockTable>() else {
            return false;
        };
        let terminals = core_tab_terminals(self, tab);
        let term_refs: Vec<&str> = terminals.iter().map(String::as_str).collect();
        !table
            .tab_summary(None, &[], &term_refs, Instant::now())
            .is_empty()
    }

    /// Builds the interactive lock badge for a Herdr 2 tab, if it holds or waits on locks.
    pub(crate) fn core_tab_lock_badge(
        &self,
        tab: &Tab,
        tab_label: &str,
        cx: &mut Context<Self>,
    ) -> Option<LockBadge> {
        let table = cx.try_global::<LockTable>()?;
        let terminals = core_tab_terminals(self, tab);
        let term_refs: Vec<&str> = terminals.iter().map(String::as_str).collect();
        let summary = table.tab_summary(None, &[], &term_refs, Instant::now());
        if summary.is_empty() {
            return None;
        }
        let waiting = summary.is_waiting();
        let tooltip = format_lock_tooltip(&summary);
        let target = LockInspectTarget {
            tab_label: tab_label.to_owned(),
            daemon: None,
            panes: Vec::new(),
            terminals,
        };
        Some(LockBadge {
            waiting,
            tooltip,
            on_click: Box::new(cx.listener(move |this, _, window, cx| {
                this.open_lock_inspect(target.clone(), window, cx);
            })),
        })
    }
}
