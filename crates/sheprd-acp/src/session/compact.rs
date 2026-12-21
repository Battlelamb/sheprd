//! Shrinks old tool output before the transcript drops whole entries.
//!
//! Some agents, such as Antigravity, return every command's full output, so
//! a long turn fills the text budget with tool results within a few hundred
//! steps. Dropping the oldest entries then removes the person's prompts
//! first, and with them the turns clients group the conversation into.
//! Clipping finished tools' text keeps the conversation's shape for much
//! longer; whole entries are dropped only once that is not enough.

use sheprd_chat_protocol::{
    Change, Draft, Entry, EntryKind, RailAction, RailBadge, RailCell, RailCheckItem, RailComponent,
    RailMetric, RailPanel, RailProgress, ToolContent, ToolStatus, WorktreeRailPanel,
};

use super::{MAX_ENTRIES, MAX_TRANSCRIPT_TEXT};

/// The most bytes of one text block a finished tool keeps once the
/// transcript is over its text budget.
pub(super) const COMPACT_TOOL_TEXT: usize = 4 * 1024;
const CLIPPED: &str = "\n… (truncated)";

/// The oldest finished tool entries with their text output clipped, as many
/// as bring the transcript within its text budget, or every one that can be
/// clipped. The newest entry, and entries past [`MAX_ENTRIES`] that are
/// dropped anyway, are left alone; so are diffs, which clients total.
pub(super) fn compacted(entries: &[Entry]) -> Vec<Entry> {
    let window = &entries[entries.len().saturating_sub(MAX_ENTRIES)..];
    let mut text: usize = window.iter().map(entry_size).sum();
    let mut clipped = Vec::new();
    let Some((_, older)) = window.split_last() else {
        return clipped;
    };
    for entry in older {
        if text <= MAX_TRANSCRIPT_TEXT {
            break;
        }
        if let Some(smaller) = clip_tool(entry) {
            text -= entry_size(entry) - entry_size(&smaller);
            clipped.push(smaller);
        }
    }
    clipped
}

/// `entry` with each long text block clipped, when it is a finished tool
/// that has one.
fn clip_tool(entry: &Entry) -> Option<Entry> {
    let EntryKind::Tool(tool) = &entry.kind else {
        return None;
    };
    if !matches!(tool.status, ToolStatus::Completed | ToolStatus::Failed) {
        return None;
    }
    let long = |content: &ToolContent| matches!(content, ToolContent::Text { text } if text.len() > COMPACT_TOOL_TEXT);
    if !tool.content.iter().any(long) {
        return None;
    }
    let mut tool = tool.clone();
    for content in &mut tool.content {
        if let ToolContent::Text { text } = content
            && text.len() > COMPACT_TOOL_TEXT
        {
            let mut cut = COMPACT_TOOL_TEXT - CLIPPED.len();
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            text.push_str(CLIPPED);
        }
    }
    Some(Entry {
        id: entry.id,
        kind: EntryKind::Tool(tool),
    })
}

/// Roughly how many text bytes an entry adds to a snapshot.
pub(crate) fn entry_size(entry: &Entry) -> usize {
    match &entry.kind {
        EntryKind::Notice {
            answers,
            details,
            text,
            ..
        } => {
            text.len()
                + details.as_ref().map_or(0, String::len)
                + answers
                    .iter()
                    .map(|answer| answer.question.len() + answer.answer.len())
                    .sum::<usize>()
        }
        EntryKind::Tool(tool) => {
            tool.title.len()
                + tool.locations.iter().map(String::len).sum::<usize>()
                + tool
                    .content
                    .iter()
                    .map(|content| match content {
                        ToolContent::Text { text } => text.len(),
                        ToolContent::Diff { new, old, path } => {
                            new.len() + old.as_ref().map_or(0, String::len) + path.len()
                        }
                        ToolContent::Terminal { id } => id.len(),
                        ToolContent::Image { .. } => 0,
                    })
                    .sum::<usize>()
        }
        EntryKind::Turn(summary) => 32 + summary.patch.as_ref().map_or(0, String::len),
        // What went ahead of the person's words travels with them.
        EntryKind::User { text, note, .. } => text.len() + note.as_ref().map_or(0, String::len),
        kind => kind.text().map_or(0, str::len),
    }
}

/// The image data an entry adds to a snapshot, counted apart from its text.
pub(super) fn entry_media(entry: &Entry) -> usize {
    match &entry.kind {
        EntryKind::Image { image, .. } => image.data.len(),
        EntryKind::Tool(tool) => tool
            .content
            .iter()
            .map(|content| match content {
                ToolContent::Image { image } => image.data.len(),
                _ => 0,
            })
            .sum(),
        _ => 0,
    }
}

/// Roughly how many bytes a logged change holds.
pub(super) fn change_size(change: &Change) -> usize {
    match change {
        Change::Push { entry } | Change::Replace { entry } => {
            entry_size(entry) + entry_media(entry)
        }
        Change::Append { text, .. }
        | Change::Draft {
            draft: Draft { text, .. },
        } => text.len(),
        Change::RailPanelUpsert { panel } => 64usize.saturating_add(rail_panel_size(panel)),
        Change::RailTabWrite { tab } => 64usize
            .saturating_add(tab.source.len())
            .saturating_add(tab.title.len()),
        Change::WorktreeRailPanels { panels } => {
            64usize.saturating_add(panels.iter().map(worktree_rail_panel_size).sum::<usize>())
        }
        _ => 64,
    }
}

fn opt_str_len(value: &Option<String>) -> usize {
    value.as_ref().map_or(0, String::len)
}

fn badge_size(badge: &Option<RailBadge>) -> usize {
    badge.as_ref().map_or(0, |b| b.text.len() + 16)
}

fn action_size(action: &RailAction) -> usize {
    match action {
        RailAction::Draft { prompt } | RailAction::Send { prompt } => prompt.len() + 16,
        RailAction::OpenUrl { url } => url.len() + 16,
        RailAction::Copy { text } => text.len() + 16,
        RailAction::MergePullRequest { url } => url.len() + 16,
    }
}

fn progress_size(progress: &RailProgress) -> usize {
    32 + opt_str_len(&progress.id)
        + opt_str_len(&progress.label)
        + opt_str_len(&progress.caption)
        + progress
            .segments
            .iter()
            .map(|seg| seg.label.len() + 16)
            .sum::<usize>()
}

fn metric_size(metric: &RailMetric) -> usize {
    24 + metric.label.len() + metric.value.len() + opt_str_len(&metric.delta)
}

fn check_item_size(item: &RailCheckItem) -> usize {
    24 + item.id.len() + item.label.len() + opt_str_len(&item.detail) + badge_size(&item.badge)
}

fn component_size(component: &RailComponent) -> usize {
    match component {
        RailComponent::Text { text, .. } => 24 + text.len(),
        RailComponent::Progress(progress) => progress_size(progress),
        RailComponent::Score {
            id, label, hint, ..
        } => 24 + opt_str_len(id) + opt_str_len(label) + opt_str_len(hint),
        RailComponent::StatStrip { items } => items
            .iter()
            .map(|s| 16 + opt_str_len(&s.icon) + s.label.len())
            .sum(),
        RailComponent::Checklist { id, items } => {
            16 + opt_str_len(id) + items.iter().map(check_item_size).sum::<usize>()
        }
        RailComponent::List { id, items } => {
            16 + opt_str_len(id)
                + items
                    .iter()
                    .map(|item| {
                        24 + item.title.len()
                            + opt_str_len(&item.subtitle)
                            + opt_str_len(&item.value)
                            + badge_size(&item.badge)
                            + item.action.as_ref().map_or(0, action_size)
                    })
                    .sum::<usize>()
        }
        RailComponent::Grid { items, .. } => 16 + items.iter().map(metric_size).sum::<usize>(),
        RailComponent::Metric(metric) => metric_size(metric),
        RailComponent::Kv { rows } => rows
            .iter()
            .map(|row| {
                24 + row.key.len()
                    + row.value.len()
                    + opt_str_len(&row.url)
                    + badge_size(&row.badge)
            })
            .sum(),
        RailComponent::Callout { title, text, .. } => 24 + opt_str_len(title) + text.len(),
        RailComponent::Group {
            id,
            title,
            badge,
            items,
            ..
        } => {
            24 + opt_str_len(id)
                + title.len()
                + badge_size(badge)
                + items.iter().map(check_item_size).sum::<usize>()
        }
        RailComponent::Choice { id, options, value } => {
            24 + id.len() + options.iter().map(String::len).sum::<usize>() + opt_str_len(value)
        }
        RailComponent::Toggle { id, label, .. } => 24 + id.len() + label.len(),
        RailComponent::Actions { buttons } => buttons
            .iter()
            .map(|btn| {
                16 + btn.label.len()
                    + action_size(&btn.action)
                    + btn
                        .when
                        .iter()
                        .map(|when| when.url().len() + 24)
                        .sum::<usize>()
            })
            .sum(),
        RailComponent::Table { columns, rows } => {
            24 + columns.iter().map(String::len).sum::<usize>()
                + rows
                    .iter()
                    .flat_map(|row| row.iter())
                    .map(|cell| match cell {
                        RailCell::Text(text) => 8 + text.len(),
                        RailCell::Badge(badge) => 16 + badge.text.len(),
                    })
                    .sum::<usize>()
        }
        RailComponent::Log { lines } => lines.iter().map(|line| 16 + line.text.len()).sum(),
        RailComponent::Divider => 16,
    }
}

fn rail_panel_size(panel: &RailPanel) -> usize {
    64 + panel.id.len()
        + panel.title.len()
        + opt_str_len(&panel.icon)
        + badge_size(&panel.badge)
        + panel.below_header.as_ref().map_or(0, progress_size)
        + panel.body.iter().map(component_size).sum::<usize>()
}

fn worktree_rail_panel_size(entry: &WorktreeRailPanel) -> usize {
    32 + opt_str_len(&entry.owner) + rail_panel_size(&entry.panel)
}
