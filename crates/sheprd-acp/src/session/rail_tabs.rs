//! Tabs in the chat right sidebar: the agent writes them with its
//! `rail_tab_write` tool, the person closes, reopens, and turns them on with
//! the rail's **+** button. What the agent should know of them rides on the
//! next prompt's note ([`note`]).

use super::{Session, Update};
use sheprd_chat_protocol::{Change, Command, RailTab, RailTabs, Rejection, rail_tab};

impl<R: FnMut(Update)> Session<R> {
    /// Carries out one rail tab command.
    pub(super) fn rail_tab_command(&mut self, command: Command) -> Result<(), Rejection> {
        match command {
            Command::WriteRailTab { id, title, source } => self.write_rail_tab(id, title, source),
            Command::CloseRailTab { id } => {
                if self
                    .transcript
                    .rail_tabs
                    .open
                    .iter()
                    .any(|tab| tab.id == id)
                {
                    self.emit(Change::RailTabClose { id });
                }
                Ok(())
            }
            Command::ReopenRailTab { id } => {
                let tabs = &self.transcript.rail_tabs;
                if !tabs.closed.iter().any(|tab| tab.id == id) {
                    return Ok(());
                }
                if tabs.open.len() >= rail_tab::MAX_OPEN {
                    return Err(Rejection::TooManyRailPanels);
                }
                self.emit(Change::RailTabReopen { id });
                Ok(())
            }
            Command::SetRailTabs { on } => {
                if self.transcript.rail_tabs.on != on {
                    self.emit(Change::RailTabsOn { on });
                }
                Ok(())
            }
            _ => Err(Rejection::Other),
        }
    }

    fn write_rail_tab(
        &mut self,
        id: String,
        title: String,
        source: String,
    ) -> Result<(), Rejection> {
        let tabs = &self.transcript.rail_tabs;
        let version = tabs.get(&id).map_or(1, |tab| tab.version.saturating_add(1));
        let tab = RailTab {
            id,
            title: title.trim().to_owned(),
            source,
            version,
        };
        if !tab.fits() {
            return Err(Rejection::InvalidRailPanel);
        }
        if tabs.get(&tab.id).is_none() && tabs.open.len() >= rail_tab::MAX_OPEN {
            return Err(Rejection::TooManyRailPanels);
        }
        self.emit(Change::RailTabWrite { tab: Box::new(tab) });
        Ok(())
    }
}

/// What the agent hears of `tabs` with a prompt: whether the person wants
/// results in tabs, which are open, and which they closed. `None` when
/// there is nothing to say.
pub(crate) fn note(tabs: &RailTabs) -> Option<String> {
    if tabs.is_empty() {
        return None;
    }
    let names = |list: &[RailTab]| {
        list.iter()
            .map(|tab| format!("`{}` ({})", tab.id, tab.title))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = if tabs.on {
        String::from(
            "The person pressed + in the chat's right pane: they want more UI. Show results, \
             views, and tools there as tabs with the `rail_tab_write` tool when they help, \
             updating a tab by its id rather than opening a new one for the same thing.",
        )
    } else {
        String::from(
            "The person turned the right pane's tabs off: answer in the chat, and write a tab \
             only when they ask for one.",
        )
    };
    if !tabs.open.is_empty() {
        text.push_str(&format!("\nOpen tabs: {}.", names(&tabs.open)));
    }
    if !tabs.closed.is_empty() {
        text.push_str(&format!(
            "\nThe person closed: {}. Do not write those again unless they ask.",
            names(&tabs.closed)
        ));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{RailTab, RailTabs, note};

    fn tab(id: &str) -> RailTab {
        RailTab {
            id: id.to_owned(),
            title: id.to_uppercase(),
            source: "return sheprd.mod {}".to_owned(),
            version: 1,
        }
    }

    #[test]
    fn the_note_says_what_the_person_wants_and_closed() {
        assert_eq!(note(&RailTabs::default()), None);
        let tabs = RailTabs {
            on: true,
            open: vec![tab("bench")],
            closed: vec![tab("logo")],
        };
        let text = note(&tabs).unwrap_or_default();
        assert!(text.contains("pressed +"));
        assert!(text.contains("`bench` (BENCH)"));
        assert!(text.contains("closed: `logo` (LOGO). Do not write those again"));
        let off = RailTabs {
            closed: vec![tab("logo")],
            ..RailTabs::default()
        };
        assert!(
            note(&off)
                .unwrap_or_default()
                .contains("turned the right pane's tabs off")
        );
    }
}
