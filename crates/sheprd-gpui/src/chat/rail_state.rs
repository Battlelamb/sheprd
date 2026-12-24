//! Local UI state for the chat right sidebar: whether the user explicitly
//! opened an empty sidebar, whether the `Sections` customize panel is open,
//! fold state for agent panels and nested groups, and local interactive values
//! for agent-panel checkboxes, toggles, and choices.

use std::{cell::RefCell, collections::HashSet};

use sheprd_chat_protocol::{RailComponent, RailPanel, WorktreeRailPanel};

/// Namespaced state key for a worktree-scoped rail panel so it never collides
/// with a tab-scoped panel sharing the same `id`.
pub(crate) fn worktree_state_key(id: &str) -> String {
    format!("worktree:{id}")
}

#[cfg(test)]
mod tests;

/// Bounded cap per control map so a long-lived chat pane never accumulates
/// unbounded UI state; older entries are evicted when a live control writes at
/// capacity, and entries for removed panels or controls are pruned on update.
const MAX_STATE_ENTRIES: usize = 256;

#[derive(Clone, Debug)]
struct BoundedMap<K, V> {
    entries: Vec<(K, V)>,
}

impl<K, V> Default for BoundedMap<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<K: Eq, V> BoundedMap<K, V> {
    fn get(&self, key: &K) -> Option<&V> {
        self.entries
            .iter()
            .rev()
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    fn insert(&mut self, key: K, value: V) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= MAX_STATE_ENTRIES {
            self.entries.remove(0);
        }
        self.entries.push((key, value));
    }

    fn remove(&mut self, key: &K) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            self.entries.remove(pos);
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.entries.retain(|(k, _)| keep(k));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RailPanelState {
    /// True once the user explicitly clicked `◫` while the sidebar had no
    /// content, keeping it open on an empty chat until they hide it again.
    pub(crate) pinned_open: bool,
    /// Whether the inline `Sections` visibility & order panel is open.
    pub(crate) customize_open: bool,
    /// Which of the agent's tabs is in front, and what the person saw.
    pub(crate) tabs: super::rail_tabs::TabsUi,
    /// GitHub job IDs the person expanded, independent of check order.
    open_jobs: BoundedMap<u64, ()>,
    /// Whether the checks still running are listed, not only counted.
    pub(crate) running_checks_open: bool,
    /// A panel remembers its initial state even if another chat changes the default.
    panel_open: RefCell<BoundedMap<String, bool>>,
    /// Nested group folds keyed by `(panel_id, group_key)`.
    group_open: BoundedMap<(String, String), bool>,
    /// User-toggled interactive checkbox values keyed by `(panel_id, item_id)`.
    checks: BoundedMap<(String, String), bool>,
    /// User-toggled switch values keyed by `(panel_id, toggle_id)`.
    toggles: BoundedMap<(String, String), bool>,
    /// User-selected segmented choice values keyed by `(panel_id, choice_id)`.
    choices: BoundedMap<(String, String), String>,
}

impl RailPanelState {
    /// Drops local UI state for panels and controls that no longer exist in
    /// the transcript's active tab or worktree panels.
    pub(crate) fn retain_panels(
        &mut self,
        panels: &[RailPanel],
        worktree_panels: &[WorktreeRailPanel],
    ) {
        if panels.is_empty() && worktree_panels.is_empty() {
            self.panel_open.get_mut().entries.clear();
            self.group_open = BoundedMap::default();
            self.checks = BoundedMap::default();
            self.toggles = BoundedMap::default();
            self.choices = BoundedMap::default();
            return;
        }
        let mut live_panels: HashSet<String> =
            HashSet::with_capacity(panels.len() + worktree_panels.len());
        let mut live_groups: HashSet<(String, String)> = HashSet::new();
        let mut live_checks: HashSet<(String, String)> = HashSet::new();
        let mut live_toggles: HashSet<(String, String)> = HashSet::new();
        let mut live_choices: HashSet<(String, String)> = HashSet::new();
        let groups = &mut self.group_open;
        let mut collect = |pid: String, panel: &RailPanel| {
            for comp in &panel.body {
                match comp {
                    RailComponent::Checklist { items, .. } => {
                        for item in items {
                            live_checks.insert((pid.clone(), item.id.clone()));
                        }
                    }
                    RailComponent::Group {
                        id,
                        title,
                        items,
                        open,
                        ..
                    } => {
                        let gkey = id.as_deref().unwrap_or(title.as_str()).to_owned();
                        let key = (pid.clone(), gkey);
                        if groups.get(&key).is_none() && groups.entries.len() < MAX_STATE_ENTRIES {
                            groups.insert(key.clone(), *open);
                        }
                        live_groups.insert(key);
                        for item in items {
                            live_checks.insert((pid.clone(), item.id.clone()));
                        }
                    }
                    RailComponent::Toggle { id, .. } => {
                        live_toggles.insert((pid.clone(), id.clone()));
                    }
                    RailComponent::Choice { id, .. } => {
                        live_choices.insert((pid.clone(), id.clone()));
                    }
                    _ => {}
                }
            }
            live_panels.insert(pid);
        };
        for panel in panels {
            collect(panel.id.clone(), panel);
        }
        for entry in worktree_panels {
            collect(worktree_state_key(&entry.panel.id), &entry.panel);
        }
        self.panel_open
            .get_mut()
            .retain(|pid| live_panels.contains(pid));
        self.group_open.retain(|key| live_groups.contains(key));
        self.checks.retain(|key| live_checks.contains(key));
        self.toggles.retain(|key| live_toggles.contains(key));
        self.choices.retain(|key| live_choices.contains(key));
    }

    pub(crate) fn job_open(&self, job: u64) -> bool {
        self.open_jobs.get(&job).is_some()
    }

    pub(crate) fn toggle_job(&mut self, job: u64) {
        if self.job_open(job) {
            self.open_jobs.remove(&job);
        } else {
            self.open_jobs.insert(job, ());
        }
    }

    pub(crate) fn is_panel_open(&self, panel_id: &str, starts_open: bool) -> bool {
        let key = panel_id.to_owned();
        let mut panels = self.panel_open.borrow_mut();
        if let Some(open) = panels.get(&key) {
            return *open;
        }
        panels.insert(key, starts_open);
        starts_open
    }

    pub(crate) fn toggle_panel(&mut self, panel_id: &str) -> bool {
        let open = !self.is_panel_open(panel_id, true);
        self.panel_open.get_mut().insert(panel_id.to_owned(), open);
        open
    }

    pub(crate) fn is_group_open(
        &self,
        panel_id: &str,
        group_key: &str,
        default_open: bool,
    ) -> bool {
        self.group_open
            .get(&(panel_id.to_owned(), group_key.to_owned()))
            .copied()
            .unwrap_or(default_open)
    }

    pub(crate) fn toggle_group(&mut self, panel_id: &str, group_key: &str, default_open: bool) {
        let next = !self.is_group_open(panel_id, group_key, default_open);
        let key = (panel_id.to_owned(), group_key.to_owned());
        // A later panel update can change the supplied default.
        self.group_open.insert(key, next);
    }

    pub(crate) fn is_checked(&self, panel_id: &str, item_id: &str, default: bool) -> bool {
        self.checks
            .get(&(panel_id.to_owned(), item_id.to_owned()))
            .copied()
            .unwrap_or(default)
    }

    pub(crate) fn toggle_check(&mut self, panel_id: &str, item_id: &str, default: bool) {
        let next = !self.is_checked(panel_id, item_id, default);
        let key = (panel_id.to_owned(), item_id.to_owned());
        if next == default {
            self.checks.remove(&key);
        } else {
            self.checks.insert(key, next);
        }
    }

    pub(crate) fn is_toggled(&self, panel_id: &str, toggle_id: &str, default: bool) -> bool {
        self.toggles
            .get(&(panel_id.to_owned(), toggle_id.to_owned()))
            .copied()
            .unwrap_or(default)
    }

    pub(crate) fn toggle_switch(&mut self, panel_id: &str, toggle_id: &str, default: bool) {
        let next = !self.is_toggled(panel_id, toggle_id, default);
        let key = (panel_id.to_owned(), toggle_id.to_owned());
        if next == default {
            self.toggles.remove(&key);
        } else {
            self.toggles.insert(key, next);
        }
    }

    pub(crate) fn choice<'a>(
        &'a self,
        panel_id: &str,
        choice_id: &str,
        default: &'a str,
    ) -> &'a str {
        self.choices
            .get(&(panel_id.to_owned(), choice_id.to_owned()))
            .map(String::as_str)
            .unwrap_or(default)
    }

    pub(crate) fn set_choice(&mut self, panel_id: &str, choice_id: &str, value: String) {
        let key = (panel_id.to_owned(), choice_id.to_owned());
        self.choices.insert(key, value);
    }
}
