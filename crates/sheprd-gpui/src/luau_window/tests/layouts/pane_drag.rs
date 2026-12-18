use super::{layouts_host, mounts, open_test_workspace, regions, texts};
use moonframe::Data;
use moonframe::moonframe_core::Held;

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

    // Holding Cmd (secondary), Ctrl, or Alt alone must not flash `move_cue`
    // so terminal shortcuts like Cmd-A and Option-typed symbols stay clear.
    for alone in [
        Held {
            secondary: true,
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
    ] {
        workspace.set_modifiers(alone);
        workspace.flush();
        let mut cue_texts = Vec::new();
        if let Some(cue_view) = workspace.slot("move_cue").and_then(|slot| slot.view()) {
            texts(cue_view, &mut cue_texts);
        }
        assert!(
            !cue_texts.iter().any(|t| t.contains("Drag any pane")),
            "move_cue must stay hidden for {alone:?}, got: {cue_texts:?}"
        );
    }

    // Holding Ctrl+Option (ctrl + alt) lights up the isolated `move_cue` mod.
    workspace.set_modifiers(Held {
        ctrl: true,
        alt: true,
        ..Held::default()
    });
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
