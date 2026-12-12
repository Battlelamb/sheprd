//! ChatRailHost worker invariants: timers fire (without running app actions),
//! broken reloads keep reporting load_error after subsequent views, and
//! MAX_PANES bounds loaded VMs.

use super::*;
use crate::mods::chat_rail::{ChatRailHost, MAX_PANES, RailSource};
use sheprd_mods::{Chat, Data};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

fn write_rail(root: &Path, name: &str, main: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("mod.toml"),
        format!("name = \"{name}\"\napi = 1\nplaces = [\"chat_rail\"]\n"),
    )
    .unwrap();
    fs::write(dir.join("main.luau"), main).unwrap();
    dir
}

#[test]
fn rail_timers_fire_and_refuse_app_effects_from_timers() {
    let root = tempfile::tempdir().unwrap();
    let dir = write_rail(
        root.path(),
        "timer-rail",
        "local ui = require('@sheprd/ui')\n\
         return sheprd.mod {\n\
           watch = { 'chat' },\n\
           init = function() return { label = 'initial' } end,\n\
           update = function(state, msg)\n\
             if msg == 'arm' then\n\
               state.label = 'armed'\n\
               return state, { sheprd.timer(1, 'fired') }\n\
             elseif msg == 'fired' then\n\
               state.label = 'done'\n\
               return state, { sheprd.chat_stop('c1'), sheprd.run('new_window') }\n\
             end\n\
             return state\n\
           end,\n\
           view = function(state) return ui.text(state.label) end,\n\
         }\n",
    );

    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Dir(dir)));
    host.offer(
        HashMap::from([("p1".to_owned(), Chat::default())]),
        HashSet::new(),
    );
    eventually(|| {
        host.poll();
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "initial")
            .map(|_| ())
    });

    host.send("p1", Data::from("arm")).unwrap();
    let mut effects = Vec::new();
    eventually(|| {
        let polled = host.poll();
        effects.extend(polled.effects);
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "done")
            .map(|_| ())
    });
    assert!(
        effects.is_empty(),
        "timer must not run app or chat effects: {effects:?}"
    );
    assert!(
        host.log()
            .iter()
            .any(|line| line.text.starts_with("sheprd.run ignored"))
    );
    assert!(
        host.log()
            .iter()
            .any(|line| line.text.starts_with("chat effect ignored"))
    );
}

#[test]
fn failed_reload_stays_reported_after_subsequent_views() {
    let root = tempfile::tempdir().unwrap();
    let dir = write_rail(
        root.path(),
        "live-rail",
        "local ui = require('@sheprd/ui')\n\
         return sheprd.mod {\n\
           watch = { 'chat' },\n\
           view = function(_, app) return ui.text(app.chat.pane) end,\n\
         }\n",
    );

    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Dir(dir.clone())));
    host.offer(
        HashMap::from([(
            "p1".to_owned(),
            Chat {
                pane: "p1".into(),
                ..Chat::default()
            },
        )]),
        HashSet::new(),
    );
    eventually(|| {
        host.poll();
        host.tree("p1").and_then(|t| t.as_ref()).map(|_| ())
    });
    assert!(host.error().is_none());

    // Save a syntax error and wait for the reload scan to report load_error.
    fs::write(dir.join("main.luau"), "return sheprd.mod {").unwrap();
    eventually(|| {
        host.poll();
        host.error().map(|_| ())
    });

    // Trigger another successful view of the previously loaded mod; load_error
    // must NOT be cleared until the saved file itself loads cleanly.
    host.offer(
        HashMap::from([(
            "p1".to_owned(),
            Chat {
                pane: "p1-updated".into(),
                ..Chat::default()
            },
        )]),
        HashSet::new(),
    );
    eventually(|| {
        host.poll();
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "p1-updated")
            .map(|_| ())
    });
    assert!(
        host.error().is_some(),
        "broken save must remain reported after a subsequent view"
    );
}

#[test]
fn rail_bounds_loaded_panes_to_max_panes() {
    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Builtin));
    let mut panes = HashMap::new();
    for i in 0..(MAX_PANES + 4) {
        panes.insert(
            format!("p{i}"),
            Chat {
                pane: format!("p{i}"),
                ..Chat::default()
            },
        );
    }
    host.offer(panes, HashSet::new());
    eventually(|| {
        host.poll();
        (!host.is_pending()).then_some(())
    });
    let drawn = (0..(MAX_PANES + 4))
        .filter(|i| host.tree(&format!("p{i}")).is_some())
        .count();
    assert!(
        drawn <= MAX_PANES,
        "drawn panes ({drawn}) must stay within MAX_PANES ({MAX_PANES})"
    );
}

#[test]
fn hidden_tab_keeps_rail_state_until_closed() {
    let root = tempfile::tempdir().unwrap();
    let dir = write_rail(
        root.path(),
        "stateful-rail",
        "local ui = require('@sheprd/ui')\n\
         return sheprd.mod {\n\
           watch = { 'chat' },\n\
           init = function() return { folded = false } end,\n\
           update = function(state, msg)\n\
             if msg == 'fold' then state.folded = true end\n\
             return state\n\
           end,\n\
           view = function(state, app)\n\
             return ui.text(app.chat.pane .. ':' .. (if state.folded then 'folded' else 'open'))\n\
           end,\n\
         }\n",
    );

    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Dir(dir)));
    let both = HashSet::from(["p1".to_owned(), "p2".to_owned()]);
    let p1 = || Chat {
        pane: "p1".into(),
        ..Chat::default()
    };
    let p2 = || Chat {
        pane: "p2".into(),
        ..Chat::default()
    };

    // Open tab p1 and fold a section.
    host.offer(HashMap::from([("p1".to_owned(), p1())]), both.clone());
    eventually(|| {
        host.poll();
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "p1:open")
            .map(|_| ())
    });
    host.send("p1", Data::from("fold")).unwrap();
    eventually(|| {
        host.poll();
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "p1:folded")
            .map(|_| ())
    });

    // Switch to tab p2 (p1 leaves the screen but stays in `live`).
    host.offer(HashMap::from([("p2".to_owned(), p2())]), both.clone());
    eventually(|| {
        host.poll();
        host.tree("p2")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "p2:open")
            .map(|_| ())
    });

    // Switch back to tab p1: its folded state must still be intact.
    host.offer(HashMap::from([("p1".to_owned(), p1())]), both);
    eventually(|| {
        host.poll();
        (!host.is_pending()).then_some(())
    });
    assert_eq!(
        text(host.tree("p1").unwrap().as_ref().unwrap()),
        "p1:folded"
    );

    // Close p1 (omit from `live`), then reopen p1: its state resets cleanly.
    host.offer(
        HashMap::from([("p2".to_owned(), p2())]),
        HashSet::from(["p2".to_owned()]),
    );
    eventually(|| {
        host.poll();
        host.tree("p1").is_none().then_some(())
    });
    host.offer(
        HashMap::from([("p1".to_owned(), p1())]),
        HashSet::from(["p1".to_owned(), "p2".to_owned()]),
    );
    eventually(|| {
        host.poll();
        host.tree("p1")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "p1:open")
            .map(|_| ())
    });
}

#[test]
fn visible_idle_chat_is_never_evicted_by_hidden_tabs() {
    let root = tempfile::tempdir().unwrap();
    let dir = write_rail(
        root.path(),
        "visible-rail",
        "local ui = require('@sheprd/ui')\n\
         return sheprd.mod {\n\
           watch = { 'chat' },\n\
           init = function() return { folded = false } end,\n\
           update = function(state, msg)\n\
             if msg == 'fold' then state.folded = true end\n\
             return state\n\
           end,\n\
           view = function(state, app)\n\
             return ui.text(app.chat.pane .. ':' .. (if state.folded then 'folded' else 'open'))\n\
           end,\n\
         }\n",
    );

    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Dir(dir)));
    let idle_chat = Chat {
        pane: "idle".into(),
        ..Chat::default()
    };
    let mut live: HashSet<String> = HashSet::from(["idle".to_owned()]);
    host.offer(
        HashMap::from([("idle".to_owned(), idle_chat.clone())]),
        live.clone(),
    );
    eventually(|| {
        host.poll();
        host.tree("idle")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "idle:open")
            .map(|_| ())
    });
    host.send("idle", Data::from("fold")).unwrap();
    eventually(|| {
        host.poll();
        host.tree("idle")
            .and_then(|t| t.as_ref())
            .filter(|n| text(n) == "idle:folded")
            .map(|_| ())
    });

    // Keep `idle` visible (with unchanged data) while visiting more than
    // MAX_PANES other open tabs in a second split.
    for i in 0..(MAX_PANES + 4) {
        let other = format!("tab-{i}");
        live.insert(other.clone());
        host.offer(
            HashMap::from([
                ("idle".to_owned(), idle_chat.clone()),
                (
                    other.clone(),
                    Chat {
                        pane: other.clone(),
                        ..Chat::default()
                    },
                ),
            ]),
            live.clone(),
        );
        eventually(|| {
            host.poll();
            host.tree(&other)
                .and_then(|t| t.as_ref())
                .filter(|n| text(n) == format!("{other}:open"))
                .map(|_| ())
        });
    }

    // `idle` must never have been evicted or lost its folded state.
    assert_eq!(
        host.tree("idle").and_then(|t| t.as_ref()).map(text),
        Some("idle:folded")
    );
}

#[test]
fn offer_stamped_skips_rebuilding_unchanged_visible_panes() {
    use crate::mods::chat_rail::PaneStamp;

    let mut host = ChatRailHost::default();
    host.sync(Some(RailSource::Builtin));
    let stamp = PaneStamp {
        changes: (1, 2),
        changed_len: 0,
        tick_sec: 0,
        locale: None,
        reviews_rev: 0,
        own_pull: None,
    };
    let mut builds = 0usize;
    let live = HashSet::from(["p1".to_owned()]);
    host.offer_stamped(vec![("p1".to_owned(), stamp.clone())], live.clone(), |_| {
        builds += 1;
        Some(Chat {
            pane: "p1".into(),
            ..Chat::default()
        })
    });
    assert_eq!(builds, 1);

    // Repeating the same stamp across frames must not rebuild or compare Chat.
    for _ in 0..10 {
        host.offer_stamped(vec![("p1".to_owned(), stamp.clone())], live.clone(), |_| {
            builds += 1;
            Some(Chat {
                pane: "p1".into(),
                ..Chat::default()
            })
        });
    }
    assert_eq!(builds, 1);

    // Advancing the transcript revision rebuilds exactly once.
    let updated = PaneStamp {
        changes: (1, 3),
        ..stamp
    };
    host.offer_stamped(vec![("p1".to_owned(), updated)], live, |_| {
        builds += 1;
        Some(Chat {
            pane: "p1".into(),
            ..Chat::default()
        })
    });
    assert_eq!(builds, 2);
}
