use super::Data;
use moonframe::moonframe_core::{Action, Node, Roots, Workspace};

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
        _ => {}
    }
}

#[test]
fn the_stock_mods_mount_classic_controls_and_only_opt_in_to_the_editor() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host("acp", Data::map([("available", true.into())]));
    for tools in [false, true] {
        workspace.set_host(
            "sheprd",
            Data::map([
                ("sidebar_title_height", 32_f64.into()),
                ("moonframe_tools", tools.into()),
                ("build", Data::map([("worktree", true.into())])),
            ]),
        );
        workspace.flush();
        let activity = if tools { "activity_editor" } else { "activity" };
        for (name, expected) in [
            ("header", &["header"][..]),
            ("activity", &[activity]),
            ("worktrees", &["worktrees"][..]),
            ("actions", &["sidebar_actions"]),
            ("agents", &["agents"]),
            ("devices", &["devices"]),
            ("status", &["status"]),
            ("panel", &["panel"]),
            ("build", &["build"]),
        ] {
            let slot = workspace
                .slot(name)
                .unwrap_or_else(|| panic!("missing {name}"));
            assert!(slot.error().is_none(), "{name}: {:?}", slot.error());
            let node = slot
                .view()
                .unwrap_or_else(|| panic!("missing view for {name}"));
            let mut found = Vec::new();
            regions(node, &mut found);
            assert_eq!(found, expected, "{name}");
        }
    }
}

/// Sheprd leaves the toolkit's `background` transparent on macOS so native
/// pages show through the main window. The "Make it yours" window is a mod
/// window of its own, where that showed black: the stylesheet gives it the
/// theme's dialog surface instead.
#[test]
fn the_make_it_yours_window_stands_on_the_theme_surface() {
    use moonframe::moonframe_core::{Look, Paint, Part, Rules, Token};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let workspace = Workspace::open(Roots::new([root]), true);
    assert!(
        workspace.style_error().is_none(),
        "{:?}",
        workspace.style_error()
    );
    let look = Look {
        class: vec!["feedback-window".into()],
        ..Look::default()
    };
    let background = workspace
        .stylesheet()
        .resolve(Part::Column, &look, false, &Rules::default())
        .base
        .background
        .map(|color| color.paint);
    assert_eq!(background, Some(Paint::Token(Token::Card)));
}

#[test]
fn the_shell_places_the_menu_bar_across_the_top_above_the_sidebar() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let workspace = Workspace::open(Roots::new([root]), true);
    assert!(
        workspace.shell().error().is_none(),
        "{:?}",
        workspace.shell().error()
    );
    let Node::Stack(root_column) = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing shell view"))
    else {
        panic!("shell root should be a column");
    };
    let mut first_child_regions = Vec::new();
    regions(
        root_column
            .children
            .first()
            .unwrap_or_else(|| panic!("shell root column is empty")),
        &mut first_child_regions,
    );
    assert_eq!(first_child_regions, ["menu_bar"]);
}

/// Collects all visible text strings inside `node`, including popover anchors and open popovers.
fn collect_texts(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Text(text) => out.push(text.text.clone()),
        Node::Stack(stack) => {
            for child in &stack.children {
                collect_texts(child, out);
            }
        }
        Node::Popover(popover) => {
            for child in &popover.anchor {
                collect_texts(child, out);
            }
            if popover.open {
                collect_texts(&popover.content, out);
            }
        }
        _ => {}
    }
}

/// Whether `node` contains a clickable row sending `{ command = cmd }`.
fn has_command(node: &Node, cmd: &str) -> bool {
    match node {
        Node::Stack(stack) => {
            let matches = matches!(
                &stack.action,
                Some(Action::Send { msg, .. })
                    if msg.get("command").and_then(Data::as_str) == Some(cmd)
            );
            matches || stack.children.iter().any(|child| has_command(child, cmd))
        }
        Node::Popover(popover) => {
            popover.anchor.iter().any(|child| has_command(child, cmd))
                || (popover.open && has_command(&popover.content, cmd))
        }
        _ => false,
    }
}

/// Whether `node` mounts a `worktrees` host view with the expected `hosted_header` prop.
fn has_worktrees_region_with_hosted_header(node: &Node, expected: bool) -> bool {
    match node {
        Node::View(view) if view.name == "sheprd" => {
            view.props.get("region").and_then(Data::as_str) == Some("worktrees")
                && view.props.get("hosted_header").and_then(Data::as_bool) == Some(expected)
        }
        Node::Stack(stack) => stack
            .children
            .iter()
            .any(|child| has_worktrees_region_with_hosted_header(child, expected)),
        _ => false,
    }
}

/// Whether `node` mounts a `worktrees` host view with `hosted_header = true`.
fn has_hosted_worktrees_region(node: &Node) -> bool {
    has_worktrees_region_with_hosted_header(node, true)
}

/// The Workspaces mod draws a unified Option 3 title popover (`Workspaces` /
/// `Project Groups` + host grouping) while keeping the sidebar collapse toggle
/// anchored in both views and mounting the native `worktrees` list with
/// `hosted_header = true`.
#[test]
fn the_worktrees_header_switches_views_and_keeps_sidebar_toggle() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let local = Data::map([
        ("id", "local".into()),
        ("selected", true.into()),
        (
            "project_groups",
            Data::List(vec![Data::map([
                ("id", "g1".into()),
                ("name", "Desktop Polish".into()),
                ("folded", false.into()),
            ])]),
        ),
    ]);
    let remote = Data::map([("id", "ssh:studio".into()), ("selected", false.into())]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("sidebar_title_height", 32_f64.into()),
            ("moonframe_layouts", true.into()),
            ("merge_hosts", false.into()),
            ("hide_host", false.into()),
            ("devices", Data::List(vec![local, remote])),
            (
                "workspaces",
                Data::List(vec![Data::map([
                    ("id", "w1".into()),
                    ("endpoint", "local".into()),
                    ("label", "herdr-gpui".into()),
                    ("project_group", "g1".into()),
                ])]),
            ),
        ]),
    );
    workspace.flush();

    // Closed resting state: Workspaces title, permanent sidebar toggle, native worktrees list.
    let node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    assert!(has_hosted_worktrees_region(node));
    assert!(has_command(node, "toggle_sidebar"));
    let mut resting = Vec::new();
    collect_texts(node, &mut resting);
    assert!(resting.iter().any(|t| t == "Workspaces"), "{resting:?}");
    assert!(
        !resting.iter().any(|t| t == "HOST GROUPING"),
        "popover should start closed: {resting:?}"
    );

    // Opening the title popover reveals both Sidebar View and Host Grouping sections.
    workspace.send("worktrees", "worktrees", "toggle_menu".into());
    workspace.flush();
    let open_node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    let mut open_texts = Vec::new();
    collect_texts(open_node, &mut open_texts);
    for expected in [
        "SIDEBAR VIEW",
        "Workspaces",
        "Project Groups",
        "HOST GROUPING",
        "By host",
        "Merged by project",
        "Hide host headings",
    ] {
        assert!(
            open_texts.iter().any(|t| t == expected),
            "expected `{expected}` in popover: {open_texts:?}"
        );
    }

    // Switching to Project Groups closes the popover, shows groups, and keeps toggle_sidebar.
    workspace.send(
        "worktrees",
        "worktrees",
        Data::map([("set_grouped", true.into())]),
    );
    workspace.flush();
    let grouped_node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    assert!(
        has_command(grouped_node, "toggle_sidebar"),
        "sidebar collapse toggle must stay mounted in Project Groups view"
    );
    let mut grouped_texts = Vec::new();
    collect_texts(grouped_node, &mut grouped_texts);
    assert!(
        grouped_texts.iter().any(|t| t == "Project Groups")
            && grouped_texts.iter().any(|t| t == "Desktop Polish"),
        "{grouped_texts:?}"
    );
    assert!(
        !grouped_texts.iter().any(|t| t == "HOST GROUPING"),
        "popover should close after selecting Project Groups"
    );

    // Picking a Host Grouping mode switches back to Workspaces and emits set_merge_hosts.
    workspace.take_outbox();
    workspace.send(
        "worktrees",
        "worktrees",
        Data::map([("pick_host_grouping", "merged".into())]),
    );
    workspace.flush();
    let sent = workspace.take_outbox();
    assert!(
        sent.iter().any(|(provider, _, body)| {
            provider == "sheprd"
                && body.get("set_merge_hosts").and_then(Data::as_str) == Some("merged")
        }),
        "expected set_merge_hosts=merged to provider:sheprd, got: {sent:?}"
    );
    let back_node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    assert!(has_hosted_worktrees_region(back_node));
}

/// Switching Moonframe window layout from Classic / Three-Pane to a layout that
/// does not use the Workspaces sidebar (such as Settled Stream) unmounts
/// `worktrees` so its view/grouping switcher disappears cleanly.
#[test]
fn switching_to_settled_stream_hides_worktrees_view_switcher() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("sidebar_title_height", 32_f64.into()),
            ("moonframe_layouts", true.into()),
            ("sidebar_visible", true.into()),
        ]),
    );
    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "classic".into())]),
    );
    workspace.flush();
    let classic_shell = format!("{:?}", workspace.shell().view());
    assert!(
        classic_shell.contains("Mount(\"worktrees\")"),
        "Classic layout should mount worktrees"
    );

    workspace.send(
        "shell",
        "shell",
        Data::map([("set_window_layout", "settled_stream".into())]),
    );
    workspace.flush();
    let settled_shell = format!("{:?}", workspace.shell().view());
    assert!(
        !settled_shell.contains("Mount(\"worktrees\")"),
        "Settled Stream should hide the worktrees view switcher"
    );
}

/// When the activity bar is disabled (`sidebar_title_height == 0`), the Luau
/// header is hidden so `worktrees` must pass `hosted_header = false` and leave
/// the native fallback toolbar intact.
#[test]
fn hidden_activity_bar_keeps_native_worktrees_toolbar() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("sidebar_title_height", 0_f64.into()),
            ("moonframe_layouts", true.into()),
        ]),
    );
    workspace.flush();
    let node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    assert!(
        has_worktrees_region_with_hosted_header(node, false),
        "expected hosted_header = false when sidebar_title_height is 0"
    );
}

/// Published `sidebar_header` translations override the English fallback text
/// in the title, popover options, and tooltips.
#[test]
fn worktrees_header_uses_published_translations() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let local = Data::map([
        ("id", "local".into()),
        ("selected", true.into()),
        ("project_groups", Data::List(Vec::new())),
    ]);
    let remote = Data::map([("id", "ssh:studio".into()), ("selected", false.into())]);
    workspace.set_host(
        "sheprd",
        Data::map([
            ("sidebar_title_height", 32_f64.into()),
            ("moonframe_layouts", true.into()),
            ("devices", Data::List(vec![local, remote])),
            (
                "sidebar_header",
                Data::map([
                    ("workspaces", "워크스페이스".into()),
                    ("project_groups", "프로젝트 그룹".into()),
                    ("sidebar_view", "사이드바 보기".into()),
                    ("host_grouping", "호스트 그룹화".into()),
                    ("by_host", "호스트별".into()),
                    ("merged", "프로젝트별로 합침".into()),
                    ("hide_host", "호스트 제목 숨기기".into()),
                ]),
            ),
        ]),
    );
    workspace.send("worktrees", "worktrees", "toggle_menu".into());
    workspace.flush();
    let node = workspace
        .slot("worktrees")
        .and_then(|s| s.view())
        .unwrap_or_else(|| panic!("missing worktrees view"));
    let mut texts = Vec::new();
    collect_texts(node, &mut texts);
    for expected in [
        "워크스페이스",
        "프로젝트 그룹",
        "사이드바 보기",
        "호스트 그룹화",
        "호스트별",
        "프로젝트별로 합침",
        "호스트 제목 숨기기",
    ] {
        assert!(
            texts.iter().any(|t| t == expected),
            "expected translated label `{expected}` in {texts:?}"
        );
    }
}

/// The right-hand panel of mods' sections is mounted beside the body even
/// while it takes no width, so Sheprd sees the layout draw it and leaves it
/// out of the body, as it does the status bar's mod items.
#[test]
fn the_shell_mounts_the_mod_panel_while_it_is_closed() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let workspace = Workspace::open(Roots::new([root]), true);
    let shell = workspace
        .shell()
        .view()
        .unwrap_or_else(|| panic!("missing shell view"));
    assert!(format!("{shell:?}").contains("Mount(\"panel\")"));
}
