use super::{layouts_host, mounts, open_test_workspace, regions, texts};
use moonframe::Data;
use moonframe::moonframe_core::{CarryModifier, Held, Node};

/// Drag-and-drop state of one rendered `split-tree` leaf (`accept.action == "pane_drop"`).
#[derive(Debug, PartialEq, Eq)]
struct LeafDrag {
    target: String,
    carried_pane: Option<String>,
    carried_scope: Option<String>,
    carry_on: Option<CarryModifier>,
}

fn pane_drop_leaves(node: &Node, found: &mut Vec<LeafDrag>) {
    match node {
        Node::Stack(stack) => {
            if let Some(pointer) = &stack.pointer
                && let Some(accept) = &pointer.accept
                && accept.get("action").and_then(Data::as_str) == Some("pane_drop")
                && let Some(target) = accept.get("target").and_then(Data::as_str)
            {
                found.push(LeafDrag {
                    target: target.to_owned(),
                    carried_pane: pointer
                        .carry
                        .as_ref()
                        .and_then(|carry| carry.get("pane"))
                        .and_then(Data::as_str)
                        .map(str::to_owned),
                    carried_scope: pointer
                        .carry
                        .as_ref()
                        .and_then(|carry| carry.get("scope"))
                        .and_then(Data::as_str)
                        .map(str::to_owned),
                    carry_on: pointer.carry_on,
                });
            }
            for child in &stack.children {
                pane_drop_leaves(child, found);
            }
        }
        Node::Split(split) => {
            for pane in &split.panes {
                for child in &pane.children {
                    pane_drop_leaves(child, found);
                }
            }
        }
        Node::Popover(popover) => {
            for child in &popover.anchor {
                pane_drop_leaves(child, found);
            }
            pane_drop_leaves(&popover.content, found);
        }
        Node::List(list) => {
            for row in &list.rows {
                pane_drop_leaves(row, found);
            }
        }
        _ => {}
    }
}

#[test]
fn ctrl_alt_drag_pane_drop_rearranges_split_tree_and_exposes_save_and_reset() {
    let (mut workspace, _fixture) = open_test_workspace();
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.flush();
    assert!(
        workspace.problems().is_empty(),
        "unexpected workspace problems: {:?}",
        workspace.problems()
    );

    // Holding no modifier, Cmd, Ctrl, Alt, or Cmd+Option must keep `move_cue`
    // hidden and leave every split-tree leaf disarmed (`carry == None`,
    // `carry_on == None`, `movable == false`) so terminal shortcuts stay clear
    // while `accept` targets stay mounted.
    for disarmed in [
        Held::default(),
        Held {
            secondary: true,
            cmd: true,
            ..Held::default()
        },
        Held {
            ctrl: true,
            ..Held::default()
        },
        Held {
            alt: true,
            ..Held::default()
        },
        Held {
            secondary: true,
            cmd: true,
            alt: true,
            ..Held::default()
        },
    ] {
        workspace.set_modifiers(disarmed);
        workspace.flush();
        let mut cue_texts = Vec::new();
        if let Some(cue_view) = workspace.slot("move_cue").and_then(|slot| slot.view()) {
            texts(cue_view, &mut cue_texts);
        }
        assert!(
            !cue_texts.iter().any(|t| t.contains("Drag any pane")),
            "move_cue must stay hidden for {disarmed:?}, got: {cue_texts:?}"
        );
        let shell_view = workspace
            .shell()
            .view()
            .unwrap_or_else(|| panic!("missing shell view for {disarmed:?}"));
        let mut shell_texts = Vec::new();
        texts(shell_view, &mut shell_texts);
        assert!(
            !shell_texts
                .iter()
                .any(|t| t.contains("Drag to reorder or split")),
            "movable veil must stay hidden for {disarmed:?}, got: {shell_texts:?}"
        );
        let mut leaves = Vec::new();
        pane_drop_leaves(shell_view, &mut leaves);
        assert_eq!(
            leaves,
            vec![
                LeafDrag {
                    target: "settled_agents".into(),
                    carried_pane: None,
                    carried_scope: None,
                    carry_on: None,
                },
                LeafDrag {
                    target: "body".into(),
                    carried_pane: None,
                    carried_scope: None,
                    carry_on: None,
                },
            ],
            "split-tree leaves must stay disarmed for {disarmed:?}"
        );
    }

    // Holding Ctrl+Option (ctrl + alt) lights up `move_cue`, renders the
    // movable handle, and arms `carry` + `carry_on = Alt` (satisfied by held)
    // on every split-tree leaf.
    let armed_mods = Held {
        ctrl: true,
        alt: true,
        ..Held::default()
    };
    workspace.set_modifiers(armed_mods);
    workspace.flush();
    let cue_view = workspace
        .slot("move_cue")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing move_cue view"));
    let mut cue_texts = Vec::new();
    texts(cue_view, &mut cue_texts);
    assert!(
        cue_texts.iter().any(|t| t.contains("Drag any pane")),
        "expected move_cue hint while ctrl+alt modifiers are held, got: {cue_texts:?}"
    );
    let armed_shell = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing shell view while armed"));
    let mut armed_texts = Vec::new();
    texts(armed_shell, &mut armed_texts);
    assert!(
        armed_texts
            .iter()
            .any(|t| t.contains("Drag to reorder or split")),
        "expected movable handle while ctrl+alt modifiers are held, got: {armed_texts:?}"
    );
    let mut armed_leaves = Vec::new();
    pane_drop_leaves(armed_shell, &mut armed_leaves);
    assert_eq!(
        armed_leaves,
        vec![
            LeafDrag {
                target: "settled_agents".into(),
                carried_pane: Some("settled_agents".into()),
                carried_scope: Some("sheprd-window".into()),
                carry_on: Some(CarryModifier::Alt),
            },
            LeafDrag {
                target: "body".into(),
                carried_pane: Some("body".into()),
                carried_scope: Some("sheprd-window".into()),
                carry_on: Some(CarryModifier::Alt),
            },
        ]
    );
    assert!(
        armed_leaves
            .iter()
            .all(|leaf| leaf.carry_on.is_some_and(|m| m.held(armed_mods))),
        "carry_on modifier must be satisfied by the held Ctrl+Option chord"
    );

    // Dispatch a drag hover + center drop swapping `settled_agents` onto `body`
    // using Moonframe 1.10's real `carry` message payload field.
    let drop_msg = |phase: &str| {
        Data::map([
            ("action", "pane_drop".into()),
            ("layout_id", "settled_stream".into()),
            ("phase", phase.into()),
            ("target", "body".into()),
            (
                "carry",
                Data::map([
                    ("scope", "sheprd-window".into()),
                    ("pane", "settled_agents".into()),
                ]),
            ),
            ("x", 0.5_f64.into()),
            ("y", 0.5_f64.into()),
        ])
    };
    workspace.send("shell", "shell", drop_msg("over"));
    workspace.flush();
    let hover_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing shell view during hover"));
    let mut hover_texts = Vec::new();
    texts(hover_view, &mut hover_texts);
    assert!(
        hover_texts.iter().any(|t| t.contains("Swap with")),
        "expected drop preview pill during pane-drag hover, got: {hover_texts:?}"
    );
    workspace.send("shell", "shell", drop_msg("drop"));
    workspace.flush();

    let shell = workspace.shell();
    assert!(shell.error().is_none(), "{:?}", shell.error());
    let view = shell
        .view()
        .unwrap_or_else(|| panic!("missing shell view after pane_drop"));

    let mut found_texts = Vec::new();
    texts(view, &mut found_texts);
    assert!(
        found_texts.contains(&"Save Layout") && found_texts.contains(&"Reset"),
        "expected Save Layout and Reset pills after pane_drop, got: {found_texts:?}"
    );
    let mut found_regions = Vec::new();
    regions(view, &mut found_regions);
    assert!(
        found_regions.contains(&"body"),
        "expected body region to remain mounted after swap, got: {found_regions:?}"
    );
    let mut found_mounts = Vec::new();
    mounts(view, &mut found_mounts);
    assert!(
        found_mounts.contains(&"settled_agents"),
        "expected settled_agents to remain mounted after swap, got: {found_mounts:?}"
    );

    // Resetting clears the rearranged tree and hides Save Layout / Reset.
    workspace.send(
        "shell",
        "shell",
        Data::map([("reset_layout_tree", true.into())]),
    );
    workspace.flush();
    let reset_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing view after reset"));
    let mut after_reset = Vec::new();
    texts(reset_view, &mut after_reset);
    assert!(
        !after_reset.contains(&"Save Layout"),
        "expected Save Layout to hide after reset, got: {after_reset:?}"
    );
}
