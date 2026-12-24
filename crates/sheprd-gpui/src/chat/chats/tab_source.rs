//! Loads the Luau of the rail tab in front (`Command::LoadRailTab`): the
//! transcript names each tab's version by hash only.

use super::ChatPane;
use crate::chat::rail_tabs::Front;

impl ChatPane {
    /// Drops the empty tab **+** opened when the program refused to turn the
    /// tabs on. Returns whether it did.
    pub(crate) fn follow_tab_ask(&mut self) -> bool {
        let tabs = &mut self.rail_state.tabs;
        let Some(rejected) = tabs.asking().and_then(|id| self.session.take_ack(id)) else {
            return false;
        };
        let before = (tabs.front.clone(), tabs.blank);
        tabs.answered(rejected);
        (tabs.front.clone(), tabs.blank) != before
    }

    /// Asks for the front tab's source once per version, when it is not held.
    pub(crate) fn flush_tab_source(&mut self) {
        let Front::Tab(id) = &self.rail_state.tabs.front else {
            return;
        };
        if self.link.is_none() || !self.session.welcomed() {
            return;
        }
        let (sources, transcript) = self.session.tab_sources();
        let Some(tab) = transcript.rail_tabs.open.iter().find(|tab| tab.id == *id) else {
            return;
        };
        let Some(message) = sources.request(tab) else {
            return;
        };
        let sent = self
            .link
            .as_ref()
            .is_some_and(|(_, link)| link.send(message).is_ok());
        if !sent {
            sources.unsent(tab);
        }
    }
}
