//! Verifies user-created custom layouts appear in the top-right Layout Switcher
//! select, mount their configured slots or `split-tree` arrangements, support
//! live Cmd-drag `pane_drop` moves, and preserve `region "body"`.
use super::Data;
use moonframe::moonframe_core::{Held, Node, Roots, Workspace};

fn texts<'a>(node: &'a Node, found: &mut Vec<&'a str>) {
    match node {
        Node::Text(text) => found.push(&text.text),
        Node::Stack(stack) => {
            for child in &stack.children {
                texts(child, found);
            }
        }
        Node::Split(split) => {
            for pane in &split.panes {
                for child in &pane.children {
                    texts(child, found);
                }
            }
        }
        Node::Popover(popover) => {
            for child in &popover.anchor {
                texts(child, found);
            }
            texts(&popover.content, found);
        }
        Node::List(list) => {
            for row in &list.rows {
                texts(row, found);
            }
        }
        _ => {}
    }
}

fn has_list(node: &Node, id: &str) -> bool {
    match node {
        Node::List(list) => list.id == id,
        Node::Stack(stack) => stack.children.iter().any(|c| has_list(c, id)),
        Node::Split(split) => split
            .panes
            .iter()
            .flat_map(|p| &p.children)
            .any(|c| has_list(c, id)),
        _ => false,
    }
}

fn regions<'a>(node: &'a Node, names: &mut Vec<&'a str>) {
    match node {
        Node::View(view) if view.name == "sheprd" => {
            names.extend(view.props.get("region").and_then(Data::as_str));
        }
        Node::Stack(stack) => {
            for child in &stack.children {
                regions(child, names);
            }
        }
        Node::Split(split) => {
            for pane in &split.panes {
                for child in &pane.children {
                    regions(child, names);
                }
            }
        }
        _ => {}
    }
}

fn mounts<'a>(node: &'a Node, names: &mut Vec<&'a str>) {
    match node {
        Node::Mount(mount) => names.push(mount.as_str()),
        Node::Stack(stack) => {
            for child in &stack.children {
                mounts(child, names);
            }
        }
        Node::Split(split) => {
            for pane in &split.panes {
                for child in &pane.children {
                    mounts(child, names);
                }
            }
        }
        _ => {}
    }
}

fn custom_layout_host_data(created_seq: f64, last_created: Option<&str>) -> Data {
    let custom = Data::map([
        ("id", "custom:deep-review".into()),
        ("slug", "deep-review".into()),
        ("name", "Deep Review".into()),
        ("origin", "Custom · Top pipeline + settled agents".into()),
        ("icon", "sparkles".into()),
        ("custom", true.into()),
        (
            "left",
            Data::map([("mod", "settled_agents".into()), ("width", 344_f64.into())]),
        ),
        (
            "top",
            Data::map([("mod", "pipeline".into()), ("height", 220_f64.into())]),
        ),
        (
            "right",
            Data::map([("mod", "details".into()), ("width", 280_f64.into())]),
        ),
        ("show_activity_bar", true.into()),
        ("show_status_bar", true.into()),
    ]);
    let mut entries = vec![
        ("dir", "/tmp/.config/sheprd/layouts".into()),
        ("layouts", Data::List(vec![custom])),
        ("user_mods", Data::List(vec!["my_panel".into()])),
        ("created_seq", created_seq.into()),
        ("errors", Data::List(Vec::new())),
    ];
    if let Some(id) = last_created {
        entries.push(("last_created", id.into()));
    }
    Data::map(entries)
}

fn layouts_host(sidebar_visible: bool, section: bool) -> Data {
    Data::map([
        ("moonframe_layouts", true.into()),
        ("section", section.into()),
        ("sidebar_visible", sidebar_visible.into()),
        ("agents_list", true.into()),
        ("workspaces", Data::List(Vec::new())),
        ("agents", Data::List(Vec::new())),
    ])
}

#[test]
fn user_created_layout_appears_in_switcher_and_auto_activates_with_body_intact() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.set_host(
        "sheprd_layouts",
        custom_layout_host_data(1.0, Some("custom:deep-review")),
    );
    workspace.flush();

    let shell = workspace.shell();
    assert!(shell.error().is_none(), "{:?}", shell.error());
    let view = shell.view().unwrap_or_else(|| panic!("missing shell view"));
    let mut found_texts = Vec::new();
    texts(view, &mut found_texts);
    assert!(
        found_texts.contains(&"Deep Review"),
        "expected active top-right trigger to display custom layout name, got: {found_texts:?}"
    );
    let mut found_regions = Vec::new();
    regions(view, &mut found_regions);
    assert!(
        found_regions.contains(&"body"),
        "expected custom layout to preserve `region \"body\"`, got: {found_regions:?}"
    );
    let mut found_mounts = Vec::new();
    mounts(view, &mut found_mounts);
    for expected in ["settled_agents", "pipeline", "details"] {
        assert!(
            found_mounts.contains(&expected),
            "expected custom layout to mount `{expected}`, got: {found_mounts:?}"
        );
    }
}

fn open_test_workspace() -> (Workspace, tempfile::TempDir) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let fixture = tempfile::tempdir().unwrap_or_else(|e| panic!("tempdir failed: {e}"));
    let components = fixture.path().join("components");
    std::fs::create_dir_all(&components).unwrap_or_else(|e| panic!("create_dir_all failed: {e}"));
    std::fs::write(
        components.join("commit-graph.luau"),
        r#"return component {
            title = "Commit graph test fixture",
            category = "Tests",
            description = "Stub for the application-provided commit graph.",
            build = function(_)
                return ui.text { "Commit graph" }
            end,
        }"#,
    )
    .unwrap_or_else(|e| panic!("write commit-graph stub failed: {e}"));
    let workspace = Workspace::open(Roots::new([root, fixture.path().to_path_buf()]), true);
    (workspace, fixture)
}

#[test]
fn cmd_drag_pane_drop_rearranges_split_tree_and_exposes_save_and_reset() {
    let (mut workspace, _fixture) = open_test_workspace();
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.flush();
    assert!(
        workspace.problems().is_empty(),
        "unexpected workspace problems: {:?}",
        workspace.problems()
    );

    // Holding Cmd (secondary) lights up the isolated `move_cue` mod.
    workspace.set_modifiers(Held {
        secondary: true,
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
        "expected move_cue hint while secondary modifier is held, got: {cue_texts:?}"
    );

    // Dispatch a Cmd-drag hover + center drop swapping `settled_agents` onto `body`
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
        "expected drop preview pill during Cmd-drag hover, got: {hover_texts:?}"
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

#[test]
fn custom_split_tree_layout_mounts_exact_leaves_with_body_intact() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let tree = Data::map([
        ("id", "root".into()),
        ("kind", "row".into()),
        (
            "a",
            Data::map([("id", "war_room".into()), ("kind", "leaf".into())]),
        ),
        (
            "b",
            Data::map([
                ("id", "right-col".into()),
                ("kind", "column".into()),
                (
                    "a",
                    Data::map([("id", "pipeline".into()), ("kind", "leaf".into())]),
                ),
                (
                    "b",
                    Data::map([("id", "body".into()), ("kind", "leaf".into())]),
                ),
            ]),
        ),
    ]);
    let custom = Data::map([
        ("id", "custom:ops-split".into()),
        ("slug", "ops-split".into()),
        ("name", "Ops Split".into()),
        ("origin", "Custom · Split-tree".into()),
        ("icon", "layout-grid".into()),
        ("custom", true.into()),
        ("tree", tree),
        ("show_activity_bar", true.into()),
        ("show_status_bar", true.into()),
    ]);
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.set_host(
        "sheprd_layouts",
        Data::map([
            ("dir", "/tmp/.config/sheprd/layouts".into()),
            ("layouts", Data::List(vec![custom])),
            ("user_mods", Data::List(Vec::new())),
            ("created_seq", 2_f64.into()),
            ("last_created", "custom:ops-split".into()),
            ("errors", Data::List(Vec::new())),
        ]),
    );
    workspace.flush();

    let shell = workspace.shell();
    assert!(shell.error().is_none(), "{:?}", shell.error());
    let view = shell
        .view()
        .unwrap_or_else(|| panic!("missing shell view for tree layout"));
    let mut found_regions = Vec::new();
    regions(view, &mut found_regions);
    assert!(
        found_regions.contains(&"body"),
        "expected custom tree layout to preserve body region, got: {found_regions:?}"
    );
    let mut found_mounts = Vec::new();
    mounts(view, &mut found_mounts);
    for expected in ["war_room", "pipeline"] {
        assert!(
            found_mounts.contains(&expected),
            "expected custom tree layout to mount `{expected}`, got: {found_mounts:?}"
        );
    }
}

#[test]
fn full_canvas_overview_keeps_host_anchor_and_activates_overview_mod() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host(
        "sheprd_theme",
        Data::map([
            ("background", "#ffffff".into()),
            ("surface", "#ffffff".into()),
        ]),
    );
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "war_room".into())]),
    );
    workspace.flush();

    let shell = workspace.shell();
    assert!(shell.error().is_none(), "{:?}", shell.error());
    let view = shell
        .view()
        .unwrap_or_else(|| panic!("missing shell view in war_room"));
    let mut found_regions = Vec::new();
    regions(view, &mut found_regions);
    assert!(
        found_regions.contains(&"host"),
        "expected full-canvas war_room to keep `region \"host\"` mounted, got: {found_regions:?}"
    );
    let war_view = workspace
        .slot("war_room")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing war_room view"));
    let mut war_texts = Vec::new();
    texts(war_view, &mut war_texts);
    assert!(
        war_texts.contains(&"WAR ROOM"),
        "expected war_room to activate and render WAR ROOM heading, got: {war_texts:?}"
    );

    // Toggling Split Pane restores `region "body"` alongside `war_room`.
    workspace.send(
        "shell",
        "shell",
        Data::map([("toggle_overview_body", true.into())]),
    );
    workspace.flush();
    let split_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing split view"));
    let mut split_regions = Vec::new();
    regions(split_view, &mut split_regions);
    assert!(
        split_regions.contains(&"body") && split_regions.contains(&"host"),
        "expected split overview to mount both host and body, got: {split_regions:?}"
    );
}

#[test]
fn preset_top3_from_war_room_activates_fallback_sidebar_and_sidebar_controls_work() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "war_room".into())]),
    );
    workspace.flush();

    // Choosing "Top 3 only" from War Room switches to settled_stream and MUST activate settled_agents.
    workspace.send(
        "shell",
        "shell",
        Data::map([("preset_layouts", "top3".into())]),
    );
    workspace.flush();
    let settled_view = workspace
        .slot("settled_agents")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing settled_agents view"));
    let mut settled_texts = Vec::new();
    texts(settled_view, &mut settled_texts);
    assert!(
        settled_texts.contains(&"Settled"),
        "expected settled_agents to activate after top3 fallback, got: {settled_texts:?}"
    );

    // Collapsing the sidebar (`sidebar_visible = false`) hides settled_agents and keeps body intact.
    workspace.set_host("sheprd", layouts_host(false, false));
    workspace.flush();
    let collapsed = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing collapsed shell view"));
    let mut collapsed_mounts = Vec::new();
    mounts(collapsed, &mut collapsed_mounts);
    assert!(
        !collapsed_mounts.contains(&"settled_agents"),
        "expected collapsed sidebar to hide settled_agents, got: {collapsed_mounts:?}"
    );
    let mut collapsed_regions = Vec::new();
    regions(collapsed, &mut collapsed_regions);
    assert!(
        collapsed_regions.contains(&"body"),
        "expected collapsed sidebar to keep body mounted, got: {collapsed_regions:?}"
    );

    // Host compact/nested `sidebar_region = true` mounts `region "sidebar"` in modern layouts too.
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.send(
        "shell",
        "shell",
        Data::map([
            ("activity_bar", 44_f64.into()),
            ("header", 34_f64.into()),
            ("left", 240_f64.into()),
            ("sidebar_region", true.into()),
            ("status_bar", 22_f64.into()),
            ("titlebar", 200_f64.into()),
        ]),
    );
    workspace.flush();
    let compact_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing compact sidebar view"));
    let mut compact_regions = Vec::new();
    regions(compact_view, &mut compact_regions);
    assert!(
        compact_regions.contains(&"sidebar") && compact_regions.contains(&"body"),
        "expected sidebar_region to mount both sidebar and body, got: {compact_regions:?}"
    );
}

#[test]
fn reset_targets_suffixed_duplicate_custom_layout_id() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let custom1 = Data::map([
        ("id", "custom:ops-deck".into()),
        ("slug", "ops-deck".into()),
        ("name", "Ops Deck".into()),
        ("origin", "Custom".into()),
        ("icon", "sparkles".into()),
        ("custom", true.into()),
        (
            "left",
            Data::map([("mod", "settled_agents".into()), ("width", 320_f64.into())]),
        ),
    ]);
    let custom2 = Data::map([
        ("id", "custom:ops-deck-2".into()),
        ("slug", "ops-deck-2".into()),
        ("name", "Ops Deck".into()),
        ("origin", "Custom".into()),
        ("icon", "sparkles".into()),
        ("custom", true.into()),
        (
            "left",
            Data::map([("mod", "war_room".into()), ("width", 360_f64.into())]),
        ),
    ]);
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.set_host(
        "sheprd_layouts",
        Data::map([
            ("dir", "/tmp/.config/sheprd/layouts".into()),
            ("layouts", Data::List(vec![custom1, custom2])),
            ("user_mods", Data::List(Vec::new())),
            ("created_seq", 2_f64.into()),
            ("last_created", "custom:ops-deck-2".into()),
            ("errors", Data::List(Vec::new())),
        ]),
    );
    workspace.flush();

    // Drag a pane inside the suffixed custom layout, then reset using its active layout_id.
    workspace.send(
        "shell",
        "shell",
        Data::map([
            ("action", "pane_drop".into()),
            ("layout_id", "custom:ops-deck-2".into()),
            ("created_seq", 2_f64.into()),
            ("phase", "drop".into()),
            ("target", "body".into()),
            (
                "carry",
                Data::map([
                    ("scope", "sheprd-window".into()),
                    ("pane", "war_room".into()),
                ]),
            ),
            ("x", 0.5_f64.into()),
            ("y", 0.5_f64.into()),
        ]),
    );
    workspace.flush();
    let rearranged_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing rearranged view"));
    let mut texts_before = Vec::new();
    texts(rearranged_view, &mut texts_before);
    assert!(texts_before.contains(&"Save Layout"));

    workspace.send(
        "shell",
        "shell",
        Data::map([
            ("reset_layout_tree", true.into()),
            ("layout_id", "custom:ops-deck-2".into()),
            ("created_seq", 2_f64.into()),
        ]),
    );
    workspace.flush();
    let reset_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing reset view"));
    let mut texts_after = Vec::new();
    texts(reset_view, &mut texts_after);
    assert!(
        !texts_after.contains(&"Save Layout"),
        "expected Reset to clear custom:ops-deck-2 tree, got: {texts_after:?}"
    );
}

#[test]
fn section_false_preserves_modern_sidebar_overview_and_drag_while_section_true_collapses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);

    // Rust always publishes `section` as a boolean (`false` in normal windows).
    workspace.set_host("sheprd", layouts_host(true, false));
    workspace.flush();

    let normal_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing normal shell view"));
    let mut normal_mounts = Vec::new();
    mounts(normal_view, &mut normal_mounts);
    assert!(
        normal_mounts.contains(&"settled_agents"),
        "expected section=false to keep settled_agents mounted, got: {normal_mounts:?}"
    );
    let mut normal_regions = Vec::new();
    regions(normal_view, &mut normal_regions);
    assert!(
        normal_regions.contains(&"body"),
        "expected section=false to keep body mounted, got: {normal_regions:?}"
    );

    // Full-canvas overview layout stays on its overview when `section == false`.
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "war_room".into())]),
    );
    workspace.flush();
    let overview_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing war_room overview view"));
    let mut overview_mounts = Vec::new();
    mounts(overview_view, &mut overview_mounts);
    assert!(
        overview_mounts.contains(&"war_room"),
        "expected section=false to keep war_room mounted, got: {overview_mounts:?}"
    );

    // Entering a host section (`section == true`) collapses to `body`.
    workspace.set_host("sheprd", layouts_host(true, true));
    workspace.flush();
    let section_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing section shell view"));
    let mut section_mounts = Vec::new();
    mounts(section_view, &mut section_mounts);
    assert!(
        !section_mounts.contains(&"war_room"),
        "expected section=true to zoom to body and hide war_room, got: {section_mounts:?}"
    );
    let mut section_regions = Vec::new();
    regions(section_view, &mut section_regions);
    assert!(
        section_regions.contains(&"body"),
        "expected section=true to keep body mounted, got: {section_regions:?}"
    );
}

#[test]
fn merged_hosts_unifies_projects_across_hosts_and_backends_in_project_dock_and_switcher() {
    let (mut workspace, _fixture) = open_test_workspace();
    let ws1 = Data::map([
        ("id", "w1".into()),
        ("endpoint", "local".into()),
        ("host", "Local".into()),
        ("backend", "herdr".into()),
        ("backend_label", "H1".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "herdr-gpui".into()),
        ("label", "feat/layouts".into()),
        ("branch", "feat/layouts".into()),
        ("linked", true.into()),
        ("show_host", true.into()),
        ("show_backend", true.into()),
        ("host_count", 2_f64.into()),
        ("backend_count", 2_f64.into()),
        ("focused", true.into()),
    ]);
    let ws2 = Data::map([
        ("id", "w2".into()),
        ("endpoint", "ssh:studio".into()),
        ("host", "studio".into()),
        ("backend", "herdr-core".into()),
        ("backend_label", "H2".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "sheprd".into()),
        ("label", "fix/relay".into()),
        ("branch", "fix/relay".into()),
        ("linked", true.into()),
        ("show_host", true.into()),
        ("show_backend", true.into()),
        ("host_count", 2_f64.into()),
        ("backend_count", 2_f64.into()),
    ]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("merge_hosts", true.into()),
            ("multi", true.into()),
            ("agents_list", true.into()),
            ("workspaces", Data::List(vec![ws1, ws2])),
            ("agents", Data::List(Vec::new())),
        ]),
    );
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "project_dock".into())]),
    );
    workspace.flush();

    let dock_view = workspace
        .slot("project_dock")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing project_dock view"));
    assert!(
        has_list(dock_view, "pd-projects") && has_list(dock_view, "pd-worktrees"),
        "expected project_dock columns to use virtualized ui.list"
    );
    let mut dock_texts = Vec::new();
    texts(dock_view, &mut dock_texts);
    assert!(
        dock_texts.contains(&"sheprd")
            && dock_texts.contains(&"2 wt")
            && dock_texts.contains(&"2h")
            && dock_texts.contains(&"H1·H2")
            && dock_texts.contains(&"feat/layouts")
            && dock_texts.contains(&"fix/relay")
            && dock_texts.contains(&"studio")
            && dock_texts.contains(&"H1")
            && dock_texts.contains(&"H2"),
        "expected Project Dock to merge both hosts and backends under `sheprd`, got: {dock_texts:?}"
    );

    // Opening the top-right Layout Switcher exposes the live "Merge all hosts" toggle.
    workspace.send(
        "shell",
        "shell",
        Data::map([("toggle_layout_menu", true.into())]),
    );
    workspace.flush();
    let shell_view = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing shell view with switcher open"));
    let mut switcher_texts = Vec::new();
    texts(shell_view, &mut switcher_texts);
    assert!(
        switcher_texts.contains(&"Merge all hosts"),
        "expected Merge all hosts toggle in Layout Switcher, got: {switcher_texts:?}"
    );

    // Hide host mode suppresses host names, backend chips, and host filter bars
    // in Project Dock even while `multi = true` and rows carry `host`.
    let hidden_ws1 = Data::map([
        ("id", "w1".into()),
        ("endpoint", "local".into()),
        ("host", "Local".into()),
        ("backend", "herdr".into()),
        ("backend_label", "H1".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("label", "feat/layouts".into()),
        ("branch", "feat/layouts".into()),
        ("linked", true.into()),
        ("show_host", false.into()),
        ("show_backend", false.into()),
        ("focused", true.into()),
    ]);
    let hidden_ws2 = Data::map([
        ("id", "w2".into()),
        ("endpoint", "ssh:studio".into()),
        ("host", "studio".into()),
        ("backend", "herdr-core".into()),
        ("backend_label", "H2".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("label", "fix/relay".into()),
        ("branch", "fix/relay".into()),
        ("linked", true.into()),
        ("show_host", false.into()),
        ("show_backend", false.into()),
    ]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("merge_hosts", true.into()),
            ("hide_host", true.into()),
            ("multi", true.into()),
            ("agents_list", true.into()),
            ("workspaces", Data::List(vec![hidden_ws1, hidden_ws2])),
            ("agents", Data::List(Vec::new())),
        ]),
    );
    workspace.flush();
    let hidden_view = workspace
        .slot("project_dock")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing project_dock view in hide_host mode"));
    let mut hidden_texts = Vec::new();
    texts(hidden_view, &mut hidden_texts);
    assert!(
        hidden_texts.contains(&"feat/layouts") && hidden_texts.contains(&"fix/relay"),
        "worktrees must remain visible in Hide host mode, got: {hidden_texts:?}"
    );
    for forbidden in ["studio", "2h", "H1·H2", "H1", "H2", "All hosts"] {
        assert!(
            !hidden_texts.contains(&forbidden),
            "Hide host mode must omit `{forbidden}` in Project Dock, got: {hidden_texts:?}"
        );
    }
}

fn find_header_mount_parent_grow(node: &Node) -> Option<bool> {
    if let Node::Stack(stack) = node {
        for child in &stack.children {
            if matches!(child, Node::Mount(name) if name == "header") {
                return Some(
                    stack.direction == moonframe::moonframe_core::Direction::Column
                        && stack.frame.grow
                        && stack.frame.width.is_none(),
                );
            }
            if let Some(found) = find_header_mount_parent_grow(child) {
                return Some(found);
            }
        }
    }
    None
}

#[test]
fn top_header_drag_region_spans_full_width_in_classic_and_modern_layouts() {
    let (mut workspace, _fixture) = open_test_workspace();
    workspace.set_host("sheprd", layouts_host(true, false));
    for layout_id in ["settled_stream", "classic"] {
        workspace.send(
            "shell",
            "shell",
            Data::map([("set_window_layout", layout_id.into())]),
        );
        workspace.flush();
        let view = workspace
            .shell()
            .view()
            .unwrap_or_else(|| panic!("missing shell view for {layout_id}"));
        assert_eq!(
            find_header_mount_parent_grow(view),
            Some(true),
            "expected header mount to grow across the full top bar in {layout_id}"
        );
    }
}

#[test]
fn host_dock_and_host_matrix_keep_hosts_separate_even_when_merge_hosts_is_on() {
    let (mut workspace, _fixture) = open_test_workspace();
    let ws1 = Data::map([
        ("id", "w1".into()),
        ("endpoint", "local".into()),
        ("host", "Local".into()),
        ("backend_label", "H1".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "sheprd".into()),
        ("label", "local-task".into()),
        ("branch", "feat/local".into()),
        ("agent_status", "working".into()),
        ("focused", true.into()),
    ]);
    let ws2 = Data::map([
        ("id", "w2".into()),
        ("endpoint", "ssh:studio".into()),
        ("host", "studio".into()),
        ("backend_label", "H2".into()),
        ("project_id", "sheprd-labs/sheprd".into()),
        ("project_name", "sheprd".into()),
        ("repo", "sheprd".into()),
        ("label", "studio-task".into()),
        ("branch", "feat/studio".into()),
        ("agent_status", "idle".into()),
    ]);
    let dev_local = Data::map([
        ("id", "local".into()),
        ("label", "Local".into()),
        ("connected", true.into()),
        ("selected", true.into()),
        (
            "load",
            Data::map([("cpu", 35_f64.into()), ("memory", 62_f64.into())]),
        ),
        ("workspaces", Data::List(vec![ws1.clone()])),
    ]);
    let dev_studio = Data::map([
        ("id", "ssh:studio".into()),
        ("label", "studio".into()),
        ("connected", true.into()),
        ("selected", false.into()),
        (
            "load",
            Data::map([("cpu", 18_f64.into()), ("memory", 44_f64.into())]),
        ),
        ("workspaces", Data::List(vec![ws2.clone()])),
    ]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("moonframe_layouts", true.into()),
            ("section", false.into()),
            ("sidebar_visible", true.into()),
            ("merge_hosts", true.into()),
            ("multi", true.into()),
            ("devices", Data::List(vec![dev_local, dev_studio])),
            ("workspaces", Data::List(vec![ws1, ws2])),
            ("agents", Data::List(Vec::new())),
        ]),
    );

    // Host Dock: shows both hosts in Column 1, and ONLY the selected host's worktree in Column 2.
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "host_dock".into())]),
    );
    workspace.flush();
    let dock_view = workspace
        .slot("host_dock")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing host_dock view"));
    assert!(
        has_list(dock_view, "hd-hosts") && has_list(dock_view, "hd-worktrees"),
        "expected host_dock columns to use virtualized ui.list"
    );
    let mut dock_texts = Vec::new();
    texts(dock_view, &mut dock_texts);
    assert!(
        dock_texts.contains(&"Local")
            && dock_texts.contains(&"studio")
            && dock_texts.contains(&"CPU 35%")
            && dock_texts.contains(&"local-task")
            && !dock_texts.contains(&"studio-task"),
        "expected Host Dock to scope Column 2 strictly to the chosen host, got: {dock_texts:?}"
    );

    // Host Matrix: full-canvas columns showing both hosts side by side with their worktrees.
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "host_matrix".into())]),
    );
    workspace.flush();
    let matrix_view = workspace
        .slot("host_matrix")
        .and_then(|slot| slot.view())
        .unwrap_or_else(|| panic!("missing host_matrix view"));
    let mut matrix_texts = Vec::new();
    texts(matrix_view, &mut matrix_texts);
    assert!(
        matrix_texts.contains(&"Local")
            && matrix_texts.contains(&"studio")
            && matrix_texts.contains(&"local-task")
            && matrix_texts.contains(&"studio-task")
            && matrix_texts.contains(&"CPU 18%"),
        "expected Host Matrix to list each host in its own column, got: {matrix_texts:?}"
    );
}
