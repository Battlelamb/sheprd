//! Synthetic live VM session preview fixtures (`machine`, `machine-expanded`)
//! for capturing native ACP chat screenshots without booting a live VM.

use crate::machine::live::{self, ActionKind};
use gpui::App;
use sheprd_chat_protocol::{Entry, EntryId, EntryKind, Tool, ToolContent, ToolKind, ToolStatus};

const SAMPLE_VM_PNG: &[u8] =
    include_bytes!("../../../../../docs/screenshots/linux-vm-wayland/desktop-browser.png");

pub(super) fn entries() -> Vec<Entry> {
    vec![
        Entry {
            id: EntryId(1),
            kind: EntryKind::User {
                guest: None,
                text: "Open the local app in the `linux-dev` VM and click the primary button to verify the layout.".into(), // i18n: data
                files: 0,
                note: None,
            },
        },
        Entry {
            id: EntryId(2),
            kind: EntryKind::Agent {
                text: "I'm running inside `linux-dev` now—opening the page in Epiphany and clicking the control.".into(), // i18n: data
            },
        },
        Entry {
            id: EntryId(3),
            kind: EntryKind::Tool(Tool {
                call_id: "call-vm-1".into(),
                content: vec![ToolContent::Text {
                    text: "Claimed linux-dev (Linux Wayland, 1280×800)".into(), // i18n: data
                }],
                kind: ToolKind::Execute,
                locations: Vec::new(),
                parent: None,
                started_ms: None,
                status: ToolStatus::Completed,
                title: "`sheprd machine claim linux-dev`".into(), // i18n: data
            }),
        },
        Entry {
            id: EntryId(4),
            kind: EntryKind::Tool(Tool {
                call_id: "call-vm-2".into(),
                content: vec![ToolContent::Text {
                    text: "Clicked (780, 520) in linux-dev".into(), // i18n: data
                }],
                kind: ToolKind::Execute,
                locations: Vec::new(),
                parent: None,
                started_ms: None,
                status: ToolStatus::InProgress,
                title: "`sheprd machine click linux-dev 780 520`".into(), // i18n: data
            }),
        },
    ]
}

pub(super) fn seed(pane_id: &str, expanded: bool, cx: &mut App) {
    let dims = image::ImageReader::with_format(
        std::io::Cursor::new(SAMPLE_VM_PNG),
        image::ImageFormat::Png,
    )
    .into_dimensions()
    .unwrap_or((1280, 800));
    let remote = Some(("preview-host".to_owned(), "Mac Studio".to_owned())); // i18n: data
    live::note_action(
        Some(pane_id.to_owned()),
        "linux-dev".to_owned(),
        remote.clone(),
        ActionKind::Click {
            x: 780,
            y: 520,
            count: 1,
        },
        "Clicking (780, 520)".to_owned(), // i18n: data
        cx,
    );
    // Another machine of the same chat, offered beside the shown one.
    live::note_pane_use(
        Some(pane_id.to_owned()),
        "mac-tests".to_owned(),
        remote.clone(),
        false,
        cx,
    );
    crate::chat::view::seed_machine_preview(
        pane_id,
        "linux-dev".to_owned(),
        remote,
        expanded,
        SAMPLE_VM_PNG.to_vec(),
        dims,
        42_180,
        cx,
    );
}

pub(super) fn refresh_action(pane_id: &str, cx: &mut App) {
    live::note_action(
        Some(pane_id.to_owned()),
        "linux-dev".to_owned(),
        Some(("preview-host".to_owned(), "Mac Studio".to_owned())), // i18n: data
        ActionKind::Click {
            x: 780,
            y: 520,
            count: 1,
        },
        "Clicking (780, 520)".to_owned(), // i18n: data
        cx,
    );
}
