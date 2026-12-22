//! Panels the agent adds to this chat's right sidebar with `rail_upsert`.

use super::{Session, Update};
use sheprd_chat_protocol::{Change, Rejection};

impl<R: FnMut(Update)> Session<R> {
    pub(super) fn upsert_rail_panel(
        &mut self,
        panel: sheprd_chat_protocol::RailPanel,
    ) -> Result<(), Rejection> {
        if panel.validate().is_err() {
            return Err(Rejection::InvalidRailPanel);
        }
        let exists = self
            .transcript
            .rail_panels
            .iter()
            .any(|known| known.id == panel.id);
        if !exists && self.transcript.rail_panels.len() >= sheprd_chat_protocol::MAX_RAIL_PANELS {
            return Err(Rejection::TooManyRailPanels);
        }
        self.list_merge_targets(&panel)?;
        self.emit(Change::RailPanelUpsert {
            panel: Box::new(panel),
        });
        Ok(())
    }

    pub(super) fn remove_rail_panel(&mut self, id: &str) -> Result<(), Rejection> {
        if !sheprd_chat_protocol::rail::valid_id(id) {
            return Err(Rejection::InvalidRailPanel);
        }
        if self
            .transcript
            .rail_panels
            .iter()
            .any(|panel| panel.id == id)
        {
            self.emit(Change::RailPanelRemove { id: id.to_owned() });
        }
        Ok(())
    }
}
