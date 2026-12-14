use super::*;
use sheprd_session::Keeper;

fn workspace(id: &str, keeper: Keeper) -> Workspace {
    Workspace {
        ahead_behind: None,
        branch: None,
        cwd: format!("/src/{id}"),
        custom_label: false,
        id: id.to_owned(),
        keeper,
        label: id.to_owned(),
        status: sheprd_client::protocol::AgentStatus::Unknown,
        tabs: Vec::new(),
        tokens: Vec::new(),
        worktree: None,
    }
}

fn merge(order: &[&str], herdr_1: &[&str], app: &[&str]) -> Vec<String> {
    let herdr_1 = herdr_1.iter().map(|id| workspace(id, Keeper::Herdr1));
    let app: Vec<_> = app.iter().map(|id| workspace(id, Keeper::App)).collect();
    Order::new(order.iter().copied())
        .merge(herdr_1.collect(), &app)
        .into_iter()
        .map(|w| w.id)
        .collect()
}

#[test]
fn with_no_saved_order_herdr_1_lists_first() {
    assert_eq!(merge(&[], &["h1", "h2"], &["k1"]), ["h1", "h2", "k1"]);
}

#[test]
fn rows_interleave_as_the_user_placed_them() {
    assert_eq!(
        merge(&["k1", "h1", "k2", "h2"], &["h1", "h2"], &["k1", "k2"]),
        ["k1", "h1", "k2", "h2"]
    );
}

#[test]
fn new_rows_stay_with_their_keepers_neighbours() {
    // `h0` opened at the top and `k3` since the order was saved.
    assert_eq!(
        merge(&["h1", "k1", "h2"], &["h0", "h1", "h2"], &["k1", "k3"]),
        ["h0", "h1", "k1", "h2", "k3"]
    );
}

#[test]
fn a_closed_row_leaves_the_others_in_place() {
    assert_eq!(
        merge(&["h1", "k1", "h2", "h3"], &["h1", "h3"], &["k1"]),
        ["h1", "k1", "h3"]
    );
}

#[test]
fn each_keepers_own_order_wins_over_a_stale_one() {
    // Herdr 1 was reordered elsewhere, as by its own TUI, since.
    let merged = merge(&["h1", "k1", "h2"], &["h2", "h1"], &["k1"]);
    let herdr_1: Vec<_> = merged.iter().filter(|id| id.starts_with('h')).collect();
    assert_eq!(herdr_1, ["h2", "h1"]);
    assert_eq!(merged.len(), 3);
}
