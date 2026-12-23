//! Pull requests a chat watches for its agent: the chat program polls GitHub
//! on its own and wakes the agent when a check fails, when every check is
//! done, when a review or comment arrives, or when the pull request merges or
//! closes, so nobody has to ask the agent for an update.
//!
//! The chat lists what it watches in a rail panel with id [`PANEL_ID`]; this
//! module owns that panel's format so `sheprd chat watch list` reads back the
//! same rows the program writes.

use crate::{RailAction, RailComponent, RailListItem, RailPanel, RailTone};

/// The rail panel that lists a chat's watches.
pub const PANEL_ID: &str = "sheprd-watch";
/// The most pull requests one chat watches at once.
pub const MAX_WATCHES: usize = 16;

/// One watched pull request as the rail shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listed {
    /// `https://github.com/OWNER/REPO/pull/NUMBER`.
    pub url: String,
    /// Where it stands, such as `3 of 12 checks running`.
    pub status: String,
    /// `Success` once every check passed, `Danger` while one failed.
    pub tone: RailTone,
}

/// The panel that lists `watches`, or `None` when there are none.
pub fn panel(watches: &[Listed]) -> Option<RailPanel> {
    if watches.is_empty() {
        return None;
    }
    let items = watches
        .iter()
        .map(|watch| RailListItem {
            title: crate::PullRequest::parse(&watch.url)
                .map(|pull| format!("{}#{}", pull.repo, pull.number))
                .unwrap_or_else(|| watch.url.clone()),
            subtitle: Some(watch.url.clone()),
            dot: watch.tone,
            value: Some(watch.status.clone()),
            spark: None,
            badge: None,
            action: Some(RailAction::OpenUrl {
                url: watch.url.clone(),
            }),
            mono: false,
        })
        .collect();
    Some(RailPanel {
        id: PANEL_ID.to_owned(),
        title: "Watching".to_owned(),
        icon: None,
        badge: None,
        pinned: false,
        below_header: None,
        body: vec![RailComponent::List {
            id: Some(PANEL_ID.to_owned()),
            items,
        }],
    })
}

/// The watches `panels` list, read back from the panel [`panel`] writes.
pub fn listed(panels: &[RailPanel]) -> Vec<Listed> {
    let Some(panel) = panels.iter().find(|panel| panel.id == PANEL_ID) else {
        return Vec::new();
    };
    panel
        .body
        .iter()
        .filter_map(|component| match component {
            RailComponent::List { items, .. } => Some(items),
            _ => None,
        })
        .flatten()
        .filter_map(|item| {
            let url = item.subtitle.clone()?;
            crate::PullRequest::parse(&url)?;
            Some(Listed {
                url,
                status: item.value.clone().unwrap_or_default(),
                tone: item.dot,
            })
        })
        .collect()
}
