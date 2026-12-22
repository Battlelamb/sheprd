//! The `rail-tabs`, `rail-tabs-asked`, and `rail-tabs-closed` preview
//! cases: native screenshots of the agent's tabs in the rail, with a Luau
//! tab in front, the tab **+** asked for, and the closed tabs listed with the
//! last close on offer to undo.

use std::time::Instant;

use sheprd_chat_protocol::{Entry, EntryId, EntryKind, RailTab, RailTabs, Transcript, sha256_hex};

use crate::chat::{chats::ChatPane, rail_tabs::Front};

// i18n: data
const BENCH: &str = r#"local ui = require("@sheprd/ui")
return sheprd.mod {
  init = function() return { runs = 6 } end,
  update = function(state, msg)
    if type(msg) == "table" then state[msg.id] = msg.value end
    return state
  end,
  view = function(state)
    return ui.column { gap = "normal",
      ui.row { gap = "normal",
        ui.metric { value = "29 ms", label = "litehtml", tone = "success" },
        ui.metric { value = "42 ms", label = "WebKit" },
      },
      ui.chart { kind = "column", label = "Frame time", unit = "ms", points = {
        { label = "WebKit", value = 42 },
        { label = "litehtml", value = 29, tone = "success" },
        { label = "cached", value = 18, tone = "accent" },
      } },
      ui.slider { id = "runs", label = "Runs", value = state.runs, min = 1, max = 20, step = 1 },
      ui.button { label = "Send to Claude", msg = "send", tone = "accent", filled = true },
    }
  end,
}"#;

fn tab(id: &str, title: &str, version: u32) -> RailTab {
    RailTab {
        id: id.to_owned(),
        title: title.to_owned(),
        version,
        hash: sha256_hex(BENCH.as_bytes()),
    }
}

pub(super) fn apply(transcript: &mut Transcript) {
    transcript.entries = vec![
        Entry {
            id: EntryId(1),
            kind: EntryKind::User {
                guest: None,
                text: "Benchmark the new renderer against WebKit.".into(), // i18n: data
                files: 0,
                note: None,
            },
        },
        Entry {
            id: EntryId(2),
            kind: EntryKind::Agent {
                // i18n: data
                text: "litehtml is faster on every run: 29 ms against 42 ms for WebKit on the longest message. The numbers are in the Bench tab on the right.".into(),
            },
        },
    ];
    transcript.rail_tabs = RailTabs {
        on: true,
        open: vec![
            tab("bench", "Bench", 1),      // i18n: data
            tab("logo", "Sheprd logo", 2), // i18n: data
        ],
        closed: vec![tab("notes", "Release notes", 1)], // i18n: data
    };
}

pub(super) fn seed(pane: &mut ChatPane, case: &str) {
    let (sources, transcript) = pane.session.tab_sources();
    for tab in &transcript.rail_tabs.open {
        sources.hold(tab, BENCH);
    }
    let transcript = pane.session.transcript();
    pane.rail_state.tabs.sync(&transcript.rail_tabs);
    match case {
        "rail-tabs-asked" => pane.rail_state.tabs.front = Front::Asked,
        "rail-tabs-closed" => {
            pane.rail_state.tabs.closed("notes", Instant::now());
            pane.rail_state.tabs.closed_open = true;
        }
        _ => {
            if let Some(bench) = transcript.rail_tabs.open.first() {
                pane.rail_state.tabs.show(bench);
            }
        }
    }
}

/// Whether the tab in front, if any, has drawn its component.
pub(super) fn ready(view: &crate::SheprdWindow, pane: &str) -> bool {
    let Some(chat) = view.chats.pane(pane) else {
        return true;
    };
    let Front::Tab(id) = &chat.rail_state.tabs.front else {
        return true;
    };
    let Some(tab) = chat.session.transcript().rail_tabs.get(id) else {
        return true;
    };
    let Some(source) = chat.session.loaded_tabs().get(tab) else {
        return true;
    };
    !matches!(
        chat.widgets
            .luau
            .show(crate::chat::rail_tabs::key(id), source),
        crate::chat::widgets::luau::Shown::Starting
    )
}
