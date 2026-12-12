//! The order the user mixed a host's Herdr 1 and Herdr 2 rows in, kept on
//! this computer beside the workspaces the app keeps
//! (`crate::session_model::Order`). Neither keeper can hold it: each orders
//! only its own rows.

use super::{Scope, Store};

/// The most rows one host's order holds; a longer list keeps its first.
const MAX_ROWS: usize = 1024;
/// The longest workspace id the order holds; a longer one is left out.
const MAX_ID_BYTES: usize = 256;

impl Store {
    /// The workspace ids of `scope` in the order the user mixed them in,
    /// empty when they never did.
    pub(crate) fn mixed_order(&self, scope: &Scope) -> &[String] {
        self.mixed.get(scope.as_str()).map_or(&[], Vec::as_slice)
    }

    /// Saves `ids` as `scope`'s mixed order. Whether it changed.
    pub(crate) fn set_mixed_order(&mut self, scope: &Scope, ids: Vec<String>) -> bool {
        let mut ids: Vec<String> = ids
            .into_iter()
            .filter(|id| !id.is_empty() && id.len() <= MAX_ID_BYTES)
            .collect();
        ids.truncate(MAX_ROWS);
        if self.mixed_order(scope) == ids.as_slice() {
            return false;
        }
        if ids.is_empty() {
            self.mixed.remove(scope.as_str());
        } else {
            self.mixed.insert(scope.as_str().to_owned(), ids);
        }
        self.save();
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_order_is_kept_per_host_and_saved_once() {
        let mut store = Store::with_tabs(Vec::new(), None);
        let local = Scope::endpoint("here");
        assert!(store.mixed_order(&local).is_empty());
        let order = vec!["k1".to_owned(), "w1".to_owned()];
        assert!(store.set_mixed_order(&local, order.clone()));
        assert!(!store.set_mixed_order(&local, order.clone()), "unchanged");
        assert_eq!(store.mixed_order(&local), order.as_slice());
        let saved = serde_json::to_vec(&store.saved()).unwrap();
        let read = super::super::parse(&saved).unwrap();
        assert_eq!(read.mixed.get(local.as_str()), Some(&order));
        assert!(store.set_mixed_order(&local, Vec::new()));
        assert!(store.mixed.is_empty(), "an empty order leaves nothing");
    }

    #[test]
    fn an_order_stays_bounded() {
        let mut store = Store::with_tabs(Vec::new(), None);
        let local = Scope::endpoint("here");
        let mut ids: Vec<String> = (0..MAX_ROWS + 5).map(|i| format!("w{i}")).collect();
        ids.insert(0, "x".repeat(MAX_ID_BYTES + 1));
        store.set_mixed_order(&local, ids);
        assert_eq!(store.mixed_order(&local).len(), MAX_ROWS);
        assert_eq!(store.mixed_order(&local)[0], "w0");
    }
}
