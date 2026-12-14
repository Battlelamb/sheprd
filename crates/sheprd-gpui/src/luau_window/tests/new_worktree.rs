#![allow(clippy::unwrap_used)]
//! The new worktree dialog `mods/new_worktree` draws from
//! `app.sheprd_new_worktree`, and the edits it sends back.
use crate::embed::NewWorktreeEdit;
use crate::luau_window::{Action, Data, action};
use moonframe::moonframe_core::{Node, Pressed, Roots, Workspace};

fn data(value: &serde_json::Value) -> Data {
    match value {
        serde_json::Value::Null => Data::Nil,
        serde_json::Value::Bool(flag) => Data::Bool(*flag),
        serde_json::Value::Number(number) => number.as_i64().map_or_else(
            || Data::Number(number.as_f64().unwrap_or(0.)),
            Data::Integer,
        ),
        serde_json::Value::String(text) => Data::String(text.clone()),
        serde_json::Value::Array(items) => Data::List(items.iter().map(data).collect()),
        serde_json::Value::Object(map) => {
            Data::map(map.iter().map(|(key, value)| (key.clone(), data(value))))
        }
    }
}

fn state() -> serde_json::Value {
    serde_json::json!({
        "session": 7,
        "title": "New worktree",
        "repo": "sheprd",
        "tabs": [
            { "key": "new", "label": "new", "count": null, "enabled": true, "selected": true },
            { "key": "existing", "label": "existing", "count": 8, "enabled": true, "selected": false },
            { "key": "branch", "label": "branch", "count": 500, "enabled": true, "selected": false },
            { "key": "PR", "label": "PR", "enabled": true, "selected": false },
            { "key": "issues", "label": "issues", "enabled": true, "selected": false },
        ],
        "captions": {
            "name": "Name", "prompt": "First prompt", "where": "Where", "branch": "Branch",
            "base": "Base", "backend": "Backend", "cancel": "Cancel", "search": "Search",
            "source": "Worktree source", "back": "Back", "choose": "Choose a result",
        },
        "name": { "placeholder": "Default name" },
        "branch": { "value": "worktree/brave-valley" },
        "prompt": { "placeholder": "What should the agent do first?", "unasked": null },
        "hosts": {
            "rows": [
                { "id": "local", "label": "Local", "cpu": 0.03, "level": "ok", "spare": "31",
                  "tag": "current", "picked": true, "online": true },
                { "id": "ssh:m4", "label": "m4-pro-1", "cpu": 0.8, "level": "warn", "spare": "5",
                  "tag": "clone", "picked": false, "online": true },
            ],
            "more": "7 more hosts", "open": false, "rest": [],
        },
        "base": {
            "label": "HEAD (main)", "commit": "159b3c4", "enabled": true, "note": null,
            "open": false,
            "rows": [{ "index": 0, "label": "HEAD (main)", "commit": "159b3c4", "chosen": true }],
        },
        "backends": [
            { "key": "herdr", "label": "Herdr", "on": true, "enabled": true },
            { "key": "t3code", "label": "T3 Code", "on": false, "enabled": true },
            { "key": "tmux", "label": "tmux", "on": false, "enabled": true },
        ],
        "backend_hint": "Using Herdr 1 because Herdr 2 is unavailable on this computer.",
        "t3_note": null,
        "landing": {
            "terminal": { "label": "Terminal", "tiles": [
                { "key": "terminal", "label": "Shell", "icon": "app-terminal", "on": false },
            ] },
            "chat": { "label": "Chat", "tiles": [
                { "key": "chat-claude", "label": "Claude chat", "icon": null, "on": true },
            ] },
            "looking": false,
        },
        "folder": "~/.herdr/worktrees/sheprd/brave-valley",
        "create": "Create",
        "create_send": "Create and send",
        "armed": true,
        "waiting": null,
        "error": null,
    })
}

/// The stock layout's dialog draws the form from Sheprd's state, in both
/// columns, with nothing for a closed dialog.
#[test]
fn the_mod_draws_the_form_from_sheprds_state() -> anyhow::Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host("sheprd_new_worktree", data(&state()));
    workspace.flush();
    let slot = workspace
        .slot("new_worktree")
        .unwrap_or_else(|| panic!("missing the new_worktree mod"));
    assert!(slot.error().is_none(), "{:?}", slot.error());
    let view = slot.view().unwrap_or_else(|| panic!("missing its view"));
    let Node::Overlay(dialog) = view else {
        panic!("expected the worktree dialog");
    };
    assert_eq!(dialog.to.as_deref(), Some("provider:sheprd"));
    for (cmd, ctrl, shift) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let key = Pressed {
            key: "enter",
            text: None,
            cmd,
            ctrl,
            shift,
            alt: false,
        };
        let message = dialog
            .keys
            .message(dialog.dismiss.as_ref(), &key, cmd, true);
        assert_eq!(
            message.and_then(action),
            (!shift).then_some(Action::NewWorktree(NewWorktreeEdit::Submit))
        );
    }
    let debug = format!("{view:?}");
    // A key Moonframe does not know leaves a problem in its element's place.
    assert!(!debug.contains("Problem("), "{debug}");
    for text in [
        "New worktree",
        "First prompt",
        "m4-pro-1",
        "7 more hosts",
        "HEAD (main)",
        "Herdr",
        "T3 Code",
        "tmux",
        "Using Herdr 1 because Herdr 2 is unavailable on this computer.",
        "Create",
        "~/.herdr/worktrees/sheprd/brave-valley",
    ] {
        assert!(debug.contains(text), "{text} is not drawn: {debug}");
    }

    workspace.set_host("sheprd_new_worktree", Data::Nil);
    workspace.flush();
    let slot = workspace.slot("new_worktree").unwrap();
    assert!(slot.error().is_none(), "{:?}", slot.error());
    let debug = format!("{:?}", slot.view());
    assert!(!debug.contains("First prompt"), "{debug}");
    Ok(())
}

#[test]
fn all_tabs_keep_one_overlay_and_only_listings_mount_the_native_picker() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    let mut dialog = state();
    for key in ["new", "existing", "branch", "PR", "issues", "new"] {
        let listing = key != "new";
        dialog["listing"] = serde_json::json!(listing.then_some(key));
        for tab in dialog["tabs"].as_array_mut().unwrap() {
            tab["selected"] = (tab["key"] == key).into();
        }
        workspace.set_host("sheprd_new_worktree", data(&dialog));
        workspace.flush();
        let slot = workspace.slot("new_worktree").unwrap();
        assert!(slot.error().is_none(), "{:?}", slot.error());
        let Some(Node::Overlay(sheet)) = slot.view() else {
            panic!("missing overlay on {key}")
        };
        assert!(sheet.open && sheet.backdrop);
        assert_eq!((sheet.width, sheet.height), (Some(720.), Some(500.)));
        let Node::Stack(content) = sheet.content.as_ref() else {
            panic!("missing dialog")
        };
        let [header, body, footer] = content.children.as_slice() else {
            panic!("unexpected content on {key}: {content:?}")
        };
        let header = format!("{header:?}");
        for label in [
            "New worktree",
            "existing",
            "8",
            "branch",
            "500",
            "PR",
            "issues",
        ] {
            assert!(header.contains(label), "{header}");
        }
        assert_eq!(
            matches!(body, Node::View(view) if view.name == "sheprd" && view.id == "worktree_listing"),
            listing
        );
        let footer = format!("{footer:?}");
        assert!(footer.contains("Cancel"));
        assert_eq!(footer.contains("Create"), !listing);
        assert_eq!(footer.contains("Choose a result"), listing);
        assert!(!format!("{sheet:?}").contains("Problem("));
        if listing {
            let mut review = dialog.clone();
            review["listing"] = serde_json::Value::Null;
            review["review"] =
                serde_json::json!({"key": key, "label": "Login fix", "editable": key == "issues"});
            review["name"]["value"] = "Login fix".into();
            review["create"] = if key == "existing" { "Open" } else { "Create" }.into();
            workspace.set_host("sheprd_new_worktree", data(&review));
            workspace.flush();
            let slot = workspace.slot("new_worktree").unwrap();
            assert!(slot.error().is_none(), "{:?}", slot.error());
            let Some(Node::Overlay(sheet)) = slot.view() else {
                panic!("missing review on {key}")
            };
            assert_eq!((sheet.width, sheet.height), (Some(720.), Some(500.)));
            let debug = format!("{sheet:?}");
            for text in [
                "First prompt",
                "Login fix",
                "Back",
                "Terminal",
                "Chat",
                "Herdr",
                review["create"].as_str().unwrap(),
            ] {
                assert!(debug.contains(text), "{key} missing {text}");
            }
            assert_eq!(debug.contains("nw-branch-"), key == "issues");
            assert!(!debug.contains("worktree_listing") && !debug.contains("Problem("));
        }
    }
}

#[test]
fn each_dialog_message_becomes_its_edit() {
    let of = |entries: Vec<(&str, Data)>| action(&Data::map(entries));
    let edit = |edit| Some(Action::NewWorktree(edit));
    assert_eq!(
        of(vec![
            ("new_worktree", "prompt".into()),
            ("value", "Fix it".into())
        ]),
        edit(NewWorktreeEdit::Prompt("Fix it".into()))
    );
    assert_eq!(
        of(vec![
            ("new_worktree", "host".into()),
            ("id", "ssh:m4".into())
        ]),
        edit(NewWorktreeEdit::Host("ssh:m4".into()))
    );
    assert_eq!(
        of(vec![
            ("new_worktree", "base".into()),
            ("index", Data::Integer(2))
        ]),
        edit(NewWorktreeEdit::Base(2))
    );
    assert_eq!(
        of(vec![
            ("new_worktree", "sandbox".into()),
            ("index", Data::Integer(0))
        ]),
        edit(NewWorktreeEdit::Sandbox(0))
    );
    assert_eq!(
        of(vec![("new_worktree", "submit".into())]),
        edit(NewWorktreeEdit::Submit)
    );
    // A row index must be a whole, non-negative number; a name needs text.
    assert_eq!(
        of(vec![
            ("new_worktree", "base".into()),
            ("index", Data::Number(-1.))
        ]),
        None
    );
    assert_eq!(of(vec![("new_worktree", "name".into())]), None);
    assert_eq!(of(vec![("new_worktree", "other".into())]), None);
}

#[test]
fn tabs_and_footer_buttons_share_the_dialogs_control_scale() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app");
    let mut workspace = Workspace::open(Roots::new([root]), true);
    workspace.set_host("sheprd_new_worktree", data(&state()));
    workspace.flush();
    let slot = workspace.slot("new_worktree").unwrap();
    assert!(slot.error().is_none(), "{:?}", slot.error());
    let Some(Node::Overlay(sheet)) = slot.view() else {
        panic!("missing overlay");
    };
    let Node::Stack(content) = sheet.content.as_ref() else {
        panic!("missing dialog");
    };
    let [Node::Stack(header), _, Node::Stack(footer)] = content.children.as_slice() else {
        panic!("unexpected dialog layout");
    };
    // The header ends with the segmented tab track whose five segments sit at 28px.
    let Some(Node::Stack(tab_track)) = header.children.last() else {
        panic!("missing tab track");
    };
    assert_eq!(tab_track.children.len(), 5);
    for tab in &tab_track.children {
        let Node::Stack(segment) = tab else {
            panic!("expected segmented tab row, got {tab:?}");
        };
        assert_eq!(segment.frame.height, Some(28.));
    }
    // Footer actions sit on the 30px control scale instead of rem-sized medium buttons.
    let buttons: Vec<_> = footer
        .children
        .iter()
        .skip(1)
        .map(|node| match node {
            Node::Stack(row) => row,
            other => panic!("expected 30px action button row, got {other:?}"),
        })
        .collect();
    assert_eq!(buttons.len(), 2);
    for button in &buttons {
        assert_eq!(button.frame.height, Some(30.));
        assert!(button.action.is_some());
    }
    // Disarming the form drops the submit action while keeping Cancel interactive.
    let mut unarmed = state();
    unarmed["armed"] = false.into();
    workspace.set_host("sheprd_new_worktree", data(&unarmed));
    workspace.flush();
    let Some(Node::Overlay(sheet)) = workspace.slot("new_worktree").unwrap().view() else {
        panic!("missing unarmed overlay");
    };
    let Node::Stack(content) = sheet.content.as_ref() else {
        panic!("missing unarmed dialog");
    };
    let Node::Stack(footer) = &content.children[2] else {
        panic!("missing unarmed footer");
    };
    let Node::Stack(cancel) = &footer.children[1] else {
        panic!("missing cancel button");
    };
    let Node::Stack(submit) = &footer.children[2] else {
        panic!("missing submit button");
    };
    assert!(cancel.action.is_some());
    assert!(submit.action.is_none());
}

/// Moonframe starts a native provider only when the app ships its manifest:
/// without one its feed silently never reaches the mods, and a dialog the
/// layout draws from it never shows while the window holds it open.
#[test]
fn every_state_feed_has_its_provider_manifest() {
    let providers =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("moonframe/app/providers");
    for name in [
        "sheprd",
        "sheprd_device_load",
        "sheprd_load",
        "sheprd_new_worktree",
        "sheprd_theme",
    ] {
        let manifest = providers.join(name).join("provider.toml");
        assert!(manifest.is_file(), "{} is missing", manifest.display());
    }
}
