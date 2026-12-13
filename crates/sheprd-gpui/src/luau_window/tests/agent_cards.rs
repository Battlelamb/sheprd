//! The Agents panel draws its cards as the Android app does, in the look the
//! sidebar layout picks: separate cards, one block per section, compact
//! cards, or flat rows split by hairlines. No look outlines a card, and the
//! selected one always lifts with a shadow.

use super::Data;
use moonframe::moonframe_core::{Node, Roots, Stack, Workspace};

fn cards<'a>(node: &'a Node, found: &mut Vec<&'a Stack>) {
    match node {
        Node::Stack(stack) => {
            if stack
                .look
                .class
                .iter()
                .any(|class| class == "mf-agent-card")
            {
                found.push(stack);
            }
            for child in &stack.children {
                cards(child, found);
            }
        }
        Node::Split(split) => {
            for child in split.panes.iter().flat_map(|pane| &pane.children) {
                cards(child, found);
            }
        }
        Node::Popover(popover) => {
            for child in &popover.anchor {
                cards(child, found);
            }
            cards(&popover.content, found);
        }
        Node::List(list) => {
            for row in &list.rows {
                cards(row, found);
            }
        }
        _ => {}
    }
}

fn agent(pane: &str, title: &str, status: &str, focused: bool) -> Data {
    Data::map([
        ("pane", pane.into()),
        ("endpoint", "local".into()),
        ("host", "Local".into()),
        ("workspace", "w-main".into()),
        ("project_id", "repo:sheprd".into()),
        ("project_name", "sheprd".into()),
        ("name", "claude".into()),
        ("title", title.into()),
        ("preview", "Working".into()),
        ("time_label", "now".into()),
        ("status", status.into()),
        ("recency", 10.0.into()),
        ("focused", focused.into()),
    ])
}

/// The agent cards the three-pane window draws under the sidebar layout
/// called `layout`, in list order.
fn rendered(layout: &str) -> Vec<Stack> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host(
        "sheprd_theme",
        Data::map([
            ("background", "#ffffff".into()),
            ("surface", "#f8f9fa".into()),
            ("sidebar", "#f3f4f6".into()),
            ("foreground", "#111827".into()),
            ("muted", "#6b7280".into()),
            ("active", "#e5e7eb".into()),
            ("accent", "#a626a4".into()),
            ("on_accent", "#ffffff".into()),
            ("danger", "#e45649".into()),
        ]),
    );
    let ws = Data::map([
        ("id", "w-main".into()),
        ("endpoint", "local".into()),
        ("host", "Local".into()),
        ("project_id", "repo:sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "sheprd".into()),
        ("label", "sheprd".into()),
        ("branch", "main".into()),
        ("linked", false.into()),
        ("focused", true.into()),
    ]);
    let device = Data::map([
        ("id", "local".into()),
        ("label", "Local".into()),
        ("connected", true.into()),
        ("selected", true.into()),
        ("workspaces", Data::List(vec![ws.clone()])),
    ]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("sidebar_title_height", 32_f64.into()),
            ("merge_hosts", true.into()),
            ("layout", Data::map([("name", layout.into())])),
            ("devices", Data::List(vec![device])),
            ("workspaces", Data::List(vec![ws])),
            (
                "agents",
                Data::List(vec![
                    agent("p1", "Focused agent", "working", true),
                    agent("p2", "Blocked agent", "blocked", false),
                    agent("p3", "Idle agent", "idle", false),
                ]),
            ),
        ]),
    );
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "three_pane".into())]),
    );
    workspace.flush();
    let view = workspace
        .slot("settled_agents")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing settled_agents view"));
    let mut found = Vec::new();
    cards(view, &mut found);
    found.into_iter().cloned().collect()
}

/// The one card that lifts, after checking every card's common frame.
fn lifted(cards: &[Stack]) -> &Stack {
    assert_eq!(cards.len(), 3, "expected one card per agent");
    for card in cards {
        let style = &card.look.style;
        // A `gap` prop would win over the style's, even "none".
        assert_eq!(card.frame.gap, None, "the card leaves its gap to its style");
        assert_eq!(
            style.gap,
            Some(9.),
            "the status bar keeps clear of the text"
        );
    }
    let lifted: Vec<_> = cards
        .iter()
        .filter(|card| card.look.style.shadow.is_some())
        .collect();
    assert_eq!(lifted.len(), 1, "only the selected card lifts");
    assert!(
        lifted[0].look.style.background.is_some(),
        "the lifted card takes the editor background"
    );
    lifted[0]
}

#[test]
fn flat_layouts_divide_agent_rows_and_lift_the_selected_one() {
    for layout in ["normal", "comfortable", "superset", "minimal"] {
        let cards = rendered(layout);
        lifted(&cards);
        for card in &cards {
            let style = &card.look.style;
            assert!(
                style.border.is_some(),
                "{layout}: rows keep their hairline divider"
            );
            assert!(style.radius.is_none(), "{layout}: rows run edge to edge");
        }
        let filled = cards
            .iter()
            .filter(|card| card.look.style.background.is_some())
            .count();
        assert_eq!(
            filled, 1,
            "{layout}: only the selected row has a background"
        );
    }
}

#[test]
fn rounded_and_compact_layouts_draw_borderless_tinted_cards() {
    for (layout, radius) in [
        ("comfortable-rounded", 12.),
        ("orca", 12.),
        ("compact", 10.),
        ("compact-rounded", 10.),
    ] {
        let cards = rendered(layout);
        lifted(&cards);
        for card in &cards {
            let style = &card.look.style;
            assert!(
                style.border.is_none(),
                "{layout}: no card is outlined: {style:?}"
            );
            assert!(style.background.is_some(), "{layout}: every card is tinted");
            let corners = style.radius.as_ref().map(|c| c.top_left);
            assert_eq!(corners, Some(radius), "{layout}: card corners");
        }
    }
}

#[test]
fn normal_rounded_joins_a_sections_cards_into_one_block() {
    let cards = rendered("normal-rounded");
    lifted(&cards);
    let corners: Vec<_> = cards
        .iter()
        .map(|card| {
            card.look
                .style
                .radius
                .as_ref()
                .map(|radius| (radius.top_left, radius.bottom_left))
        })
        .collect();
    assert_eq!(
        corners,
        vec![Some((12., 4.)), Some((4., 4.)), Some((4., 12.))],
        "the section's ends are round and its joins tight"
    );
}
