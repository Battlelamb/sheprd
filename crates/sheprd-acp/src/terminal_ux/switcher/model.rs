//! Pure data model, `nucleo-matcher` fuzzy ranking, workspace grouping,
//! target resolution, and preview formatting for the terminal switcher and CLI.

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{CaseMatching, Normalization, Pattern},
};
use sheprd_daemon::{
    protocol::{
        ChatRecord, EndpointId, RunState, StateSnapshot, TerminalId, TerminalRecord, ThreadId,
    },
    scrollback::{REPLAY_RESET_SUFFIX, sanitize_replay},
};
use sheprd_terminal::{Emulator, Size};

/// Unique target inside the daemon: either a detached PTY shell or an agent chat.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SessionTarget {
    Terminal(TerminalId),
    Chat {
        thread_id: ThreadId,
        endpoint_id: EndpointId,
    },
}

impl SessionTarget {
    pub(crate) fn id_str(&self) -> String {
        match self {
            Self::Terminal(id) => id.as_str().to_owned(),
            Self::Chat { thread_id, .. } => thread_id.to_string(),
        }
    }

    pub(crate) fn kind_str(&self) -> &'static str {
        match self {
            Self::Terminal(_) => "terminal",
            Self::Chat { .. } => "chat",
        }
    }
}

/// Semantic color classification for a status badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BadgeKind {
    Working,
    Approval,
    Resuming,
    Idle,
    Shell,
    Exited,
    Crashed,
}

/// One selectable session row (either a shell or a chat).
#[derive(Clone, Debug)]
pub(crate) struct SessionRow {
    pub target: SessionTarget,
    pub workspace_id: Option<String>,
    pub workspace_label: String,
    pub git_branch: Option<String>,
    pub display_name: String,
    pub badge_text: &'static str,
    pub badge_kind: BadgeKind,
    pub cwd: String,
    pub updated_at: i64,
    pub subtitle: String,
    pub search_haystack: String,
}

/// Flattened row rendered in the switcher list (workspace header or selectable session).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DisplayEntry {
    WorkspaceHeader {
        label: String,
        branch: Option<String>,
        count: usize,
    },
    /// Index into `SwitcherModel::matched_indices`.
    Session(usize),
}

/// Status badge text and semantic color for a daemon chat.
pub(crate) fn badge_for_chat(state: RunState) -> (&'static str, BadgeKind) {
    match state {
        RunState::Working => ("● working", BadgeKind::Working),
        RunState::Blocked => ("◆ approval", BadgeKind::Approval),
        RunState::Resuming => ("↻ resuming", BadgeKind::Resuming),
        RunState::Idle | RunState::Running => ("○ idle", BadgeKind::Idle),
        RunState::Exited => ("✕ exited", BadgeKind::Exited),
        RunState::Crashed | RunState::Lost => ("! crashed", BadgeKind::Crashed),
    }
}

/// Status badge text and semantic color for a daemon terminal.
pub(crate) fn badge_for_terminal(state: RunState) -> (&'static str, BadgeKind) {
    match state {
        RunState::Running | RunState::Idle | RunState::Working | RunState::Blocked => {
            ("$_ shell", BadgeKind::Shell)
        }
        RunState::Resuming => ("↻ resuming", BadgeKind::Resuming),
        RunState::Exited => ("✕ exited", BadgeKind::Exited),
        RunState::Crashed | RunState::Lost => ("! crashed", BadgeKind::Crashed),
    }
}

/// Stateful model backing the interactive fuzzy switcher TUI.
pub(crate) struct SwitcherModel {
    snapshot: StateSnapshot,
    items: Vec<SessionRow>,
    query: String,
    matched_indices: Vec<usize>,
    display_entries: Vec<DisplayEntry>,
    selected: usize,
    matcher: Matcher,
}

impl SwitcherModel {
    pub(crate) fn new(snapshot: StateSnapshot, detect_git: bool) -> Self {
        let mut model = Self {
            snapshot,
            items: Vec::new(),
            query: String::new(),
            matched_indices: Vec::new(),
            display_entries: Vec::new(),
            selected: 0,
            matcher: Matcher::new(Config::DEFAULT),
        };
        model.rebuild_items(detect_git);
        model.refilter();
        model
    }

    pub(crate) fn snapshot(&self) -> &StateSnapshot {
        &self.snapshot
    }

    pub(crate) fn update_snapshot(&mut self, snapshot: StateSnapshot, detect_git: bool) {
        let prev_target = self.selected_row().map(|row| row.target.clone());
        self.snapshot = snapshot;
        self.rebuild_items(detect_git);
        self.refilter();
        if let Some(target) = prev_target
            && let Some(pos) = self
                .matched_indices
                .iter()
                .position(|&idx| self.items[idx].target == target)
        {
            self.selected = pos;
        }
    }

    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    pub(crate) fn set_query(&mut self, query: String) {
        if self.query != query {
            self.query = query;
            self.selected = 0;
            self.refilter();
        }
    }

    pub(crate) fn push_query_char(&mut self, ch: char) {
        self.query.push(ch);
        self.selected = 0;
        self.refilter();
    }

    pub(crate) fn pop_query_char(&mut self) {
        if self.query.pop().is_some() {
            self.selected = 0;
            self.refilter();
        }
    }

    pub(crate) fn clear_query(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.selected = 0;
            self.refilter();
        }
    }

    pub(crate) fn items(&self) -> &[SessionRow] {
        &self.items
    }

    pub(crate) fn matched_indices(&self) -> &[usize] {
        &self.matched_indices
    }

    pub(crate) fn display_entries(&self) -> &[DisplayEntry] {
        &self.display_entries
    }

    pub(crate) fn selected_match_index(&self) -> usize {
        self.selected
    }

    pub(crate) fn selected_row(&self) -> Option<&SessionRow> {
        let idx = *self.matched_indices.get(self.selected)?;
        self.items.get(idx)
    }

    pub(crate) fn select_target(&mut self, target: &SessionTarget) -> bool {
        if let Some(pos) = self
            .matched_indices
            .iter()
            .position(|&idx| &self.items[idx].target == target)
        {
            self.selected = pos;
            return true;
        }
        false
    }

    pub(crate) fn move_next(&mut self) {
        if !self.matched_indices.is_empty() {
            self.selected = (self.selected + 1) % self.matched_indices.len();
        }
    }

    pub(crate) fn move_prev(&mut self) {
        if !self.matched_indices.is_empty() {
            self.selected = if self.selected == 0 {
                self.matched_indices.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    fn rebuild_items(&mut self, detect_git: bool) {
        let mut ws_info: HashMap<String, (String, Option<String>)> = HashMap::new();
        for ws in self.snapshot.spaces.workspaces() {
            let label = if ws.label.trim().is_empty() {
                folder_basename(&ws.cwd).unwrap_or_else(|| ws.id.clone())
            } else {
                sanitize_display_text(&ws.label)
            };
            let branch = if detect_git && !ws.cwd.is_empty() {
                detect_git_branch(Path::new(&ws.cwd))
            } else {
                None
            };
            ws_info.insert(ws.id.clone(), (label, branch));
        }

        let mut rows =
            Vec::with_capacity(self.snapshot.chats.len() + self.snapshot.terminals.len());

        for chat in &self.snapshot.chats {
            if chat.archived {
                continue;
            }
            let (ws_label, ws_branch) = resolve_workspace_display(
                chat.workspace_id.as_deref(),
                &chat.cwd,
                &ws_info,
                detect_git,
            );
            let (badge_text, badge_kind) = badge_for_chat(chat.run_state);
            let display_name = chat
                .title
                .as_deref()
                .map(sanitize_display_text)
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| {
                    let id_str = chat.thread_id.to_string();
                    let short = short_id(&id_str);
                    format!("{} ({short})", chat.agent.name())
                });
            let subtitle = chat
                .blocked_reason
                .as_deref()
                .map(|r| format!("approval: {}", sanitize_display_text(r)))
                .or_else(|| {
                    chat.last_tool
                        .as_deref()
                        .map(|t| format!("tool: {}", sanitize_display_text(t)))
                })
                .unwrap_or_else(|| sanitize_display_text(&compact_path(&chat.cwd)));
            let search_haystack = format!(
                "{display_name} {} {ws_label} {} {} {} {}",
                chat.agent.name(),
                ws_branch.as_deref().unwrap_or(""),
                chat.cwd,
                badge_text,
                chat.thread_id,
            );
            rows.push(SessionRow {
                target: SessionTarget::Chat {
                    thread_id: chat.thread_id,
                    endpoint_id: chat.endpoint_id.clone(),
                },
                workspace_id: chat.workspace_id.clone(),
                workspace_label: ws_label,
                git_branch: ws_branch,
                display_name,
                badge_text,
                badge_kind,
                cwd: chat.cwd.clone(),
                updated_at: chat.updated_at,
                subtitle,
                search_haystack,
            });
        }

        for term in &self.snapshot.terminals {
            if term.closed {
                continue;
            }
            let (ws_label, ws_branch) = resolve_workspace_display(
                term.workspace_id.as_deref(),
                &term.cwd,
                &ws_info,
                detect_git,
            );
            let (badge_text, badge_kind) = badge_for_terminal(term.run_state);
            let display_name = terminal_display_name(term);
            let subtitle = sanitize_display_text(&compact_path(&term.cwd));
            let search_haystack = format!(
                "{display_name} shell {ws_label} {} {} {} {}",
                ws_branch.as_deref().unwrap_or(""),
                term.cwd,
                badge_text,
                term.id.as_str(),
            );
            rows.push(SessionRow {
                target: SessionTarget::Terminal(term.id.clone()),
                workspace_id: term.workspace_id.clone(),
                workspace_label: ws_label,
                git_branch: ws_branch,
                display_name,
                badge_text,
                badge_kind,
                cwd: term.cwd.clone(),
                updated_at: term.updated_at,
                subtitle,
                search_haystack,
            });
        }

        // Order by workspace order in `spaces`, then approval/working priority, then recency.
        let ws_order: HashMap<&str, usize> = self
            .snapshot
            .spaces
            .workspaces()
            .iter()
            .enumerate()
            .map(|(i, ws)| (ws.id.as_str(), i))
            .collect();

        rows.sort_by(|a, b| {
            let order_a = a
                .workspace_id
                .as_deref()
                .and_then(|id| ws_order.get(id).copied())
                .unwrap_or(usize::MAX);
            let order_b = b
                .workspace_id
                .as_deref()
                .and_then(|id| ws_order.get(id).copied())
                .unwrap_or(usize::MAX);
            order_a
                .cmp(&order_b)
                .then_with(|| a.workspace_label.cmp(&b.workspace_label))
                .then_with(|| status_priority(a.badge_kind).cmp(&status_priority(b.badge_kind)))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.display_name.cmp(&b.display_name))
        });

        self.items = rows;
    }

    fn refilter(&mut self) {
        self.matched_indices.clear();
        self.display_entries.clear();

        let trimmed = self.query.trim();
        if trimmed.is_empty() {
            self.matched_indices.extend(0..self.items.len());
            self.build_grouped_display();
        } else {
            let pattern = Pattern::parse(trimmed, CaseMatching::Ignore, Normalization::Smart);
            let mut buf = Vec::new();
            let mut scored: Vec<(u32, usize)> = Vec::new();
            for (idx, item) in self.items.iter().enumerate() {
                buf.clear();
                let haystack = Utf32Str::new(&item.search_haystack, &mut buf);
                if let Some(score) = pattern.score(haystack, &mut self.matcher) {
                    scored.push((score, idx));
                }
            }
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            for (_, idx) in scored {
                self.matched_indices.push(idx);
            }
            self.build_grouped_display();
        }

        if self.selected >= self.matched_indices.len() {
            self.selected = self.matched_indices.len().saturating_sub(1);
        }
    }

    fn build_grouped_display(&mut self) {
        if self.matched_indices.is_empty() {
            return;
        }
        // Group matched sessions by workspace while preserving match order inside each group.
        let mut group_order: Vec<(String, Option<String>)> = Vec::new();
        let mut group_members: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut group_branch: HashMap<String, Option<String>> = HashMap::new();

        for (match_pos, &item_idx) in self.matched_indices.iter().enumerate() {
            let item = &self.items[item_idx];
            let key = item
                .workspace_id
                .clone()
                .unwrap_or_else(|| format!("__label:{}", item.workspace_label));
            if !group_members.contains_key(&key) {
                group_order.push((key.clone(), Some(item.workspace_label.clone())));
                group_branch.insert(key.clone(), item.git_branch.clone());
            }
            group_members.entry(key).or_default().push(match_pos);
        }

        // Rebuild `matched_indices` in the exact grouped visual order so Up/Down moves linearly.
        let old_matched = std::mem::take(&mut self.matched_indices);
        for (key, label_opt) in group_order {
            let Some(positions) = group_members.remove(&key) else {
                continue;
            };
            let label = label_opt.unwrap_or_else(|| "General".to_owned());
            let branch = group_branch.get(&key).cloned().flatten();
            self.display_entries.push(DisplayEntry::WorkspaceHeader {
                label,
                branch,
                count: positions.len(),
            });
            for old_pos in positions {
                let new_match_idx = self.matched_indices.len();
                self.matched_indices.push(old_matched[old_pos]);
                self.display_entries
                    .push(DisplayEntry::Session(new_match_idx));
            }
        }
    }
}

fn status_priority(kind: BadgeKind) -> u8 {
    match kind {
        BadgeKind::Approval => 0,
        BadgeKind::Working => 1,
        BadgeKind::Resuming => 2,
        BadgeKind::Idle => 3,
        BadgeKind::Shell => 4,
        BadgeKind::Crashed => 5,
        BadgeKind::Exited => 6,
    }
}

fn resolve_workspace_display(
    workspace_id: Option<&str>,
    cwd: &str,
    ws_info: &HashMap<String, (String, Option<String>)>,
    detect_git: bool,
) -> (String, Option<String>) {
    if let Some(id) = workspace_id
        && let Some((label, branch)) = ws_info.get(id)
    {
        return (label.clone(), branch.clone());
    }
    let label = folder_basename(cwd).unwrap_or_else(|| "Workspace".to_owned());
    let branch = if detect_git && !cwd.is_empty() {
        detect_git_branch(Path::new(cwd))
    } else {
        None
    };
    (label, branch)
}

pub(crate) fn terminal_display_name(term: &TerminalRecord) -> String {
    if let Some(label) = term
        .label
        .as_deref()
        .map(sanitize_display_text)
        .filter(|s| !s.trim().is_empty())
    {
        return label;
    }
    if let Some(title) = term
        .title
        .as_deref()
        .map(sanitize_display_text)
        .filter(|s| !s.trim().is_empty())
    {
        return title;
    }
    if let Some(first) = term
        .argv
        .first()
        .map(|s| sanitize_display_text(s))
        .filter(|s| !s.trim().is_empty())
    {
        return folder_basename(&first).unwrap_or(first);
    }
    folder_basename(&term.cwd).unwrap_or_else(|| term.id.as_str().to_owned())
}

/// Resolves a CLI or switcher target string (`id`, prefix, label, title, or fuzzy match).
pub(crate) fn resolve_target(
    snapshot: &StateSnapshot,
    query: &str,
    allow_fuzzy: bool,
) -> Option<SessionTarget> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }

    // 1. Exact ID match (terminal id, chat thread_id, or chat endpoint_id).
    for term in &snapshot.terminals {
        if !term.closed && term.id.as_str() == q {
            return Some(SessionTarget::Terminal(term.id.clone()));
        }
    }
    for chat in &snapshot.chats {
        if !chat.archived && (chat.thread_id.to_string() == q || chat.endpoint_id.as_str() == q) {
            return Some(SessionTarget::Chat {
                thread_id: chat.thread_id,
                endpoint_id: chat.endpoint_id.clone(),
            });
        }
    }

    // 2. Prefix match on IDs.
    let mut prefix_matches = Vec::new();
    for term in &snapshot.terminals {
        if !term.closed && term.id.as_str().starts_with(q) {
            prefix_matches.push(SessionTarget::Terminal(term.id.clone()));
        }
    }
    for chat in &snapshot.chats {
        if !chat.archived
            && (chat.thread_id.to_string().starts_with(q)
                || chat.endpoint_id.as_str().starts_with(q))
        {
            prefix_matches.push(SessionTarget::Chat {
                thread_id: chat.thread_id,
                endpoint_id: chat.endpoint_id.clone(),
            });
        }
    }
    if prefix_matches.len() == 1 {
        return prefix_matches.into_iter().next();
    }

    // 3. Exact case-insensitive label/title match.
    let q_lower = q.to_ascii_lowercase();
    for term in &snapshot.terminals {
        if !term.closed
            && (term
                .label
                .as_deref()
                .is_some_and(|l| l.to_ascii_lowercase() == q_lower)
                || term
                    .title
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase() == q_lower))
        {
            return Some(SessionTarget::Terminal(term.id.clone()));
        }
    }
    for chat in &snapshot.chats {
        if !chat.archived
            && chat
                .title
                .as_deref()
                .is_some_and(|t| t.to_ascii_lowercase() == q_lower)
        {
            return Some(SessionTarget::Chat {
                thread_id: chat.thread_id,
                endpoint_id: chat.endpoint_id.clone(),
            });
        }
    }

    // 4. Top fuzzy match via `nucleo-matcher` when enabled (e.g. `sheprd-acp a <name>`).
    if allow_fuzzy {
        let mut model = SwitcherModel::new(snapshot.clone(), false);
        model.set_query(q.to_owned());
        return model.selected_row().map(|row| row.target.clone());
    }

    None
}

/// Finds the workspace in `snapshot.spaces` whose `cwd` best matches `cwd` (longest prefix).
pub(crate) fn workspace_for_cwd(snapshot: &StateSnapshot, cwd: &str) -> Option<String> {
    let target = Path::new(cwd);
    let mut best: Option<(&str, usize)> = None;
    for ws in snapshot.spaces.workspaces() {
        if ws.cwd.is_empty() {
            continue;
        }
        let ws_path = Path::new(&ws.cwd);
        if target == ws_path || target.starts_with(ws_path) {
            let depth = ws.cwd.len();
            if best.is_none_or(|(_, best_len)| depth > best_len) {
                best = Some((ws.id.as_str(), depth));
            }
        }
    }
    best.map(|(id, _)| id.to_owned())
}

/// Returns the next or previous session in the same workspace as `current`
/// (falling back to all sessions if the workspace only has one session).
pub(crate) fn cycle_session_in_workspace(
    snapshot: &StateSnapshot,
    current: &SessionTarget,
    forward: bool,
) -> Option<SessionTarget> {
    let model = SwitcherModel::new(snapshot.clone(), false);
    let rows = model.items();
    if rows.len() <= 1 {
        return None;
    }
    let current_ws = rows
        .iter()
        .find(|row| &row.target == current)
        .and_then(|row| row.workspace_id.as_deref());

    let peer_targets: Vec<&SessionTarget> = rows
        .iter()
        .filter(|row| row.workspace_id.as_deref() == current_ws)
        .map(|row| &row.target)
        .collect();

    let pool: Vec<&SessionTarget> = if peer_targets.len() > 1 {
        peer_targets
    } else {
        rows.iter().map(|row| &row.target).collect()
    };

    let pos = pool.iter().position(|t| *t == current)?;
    let next_pos = if forward {
        (pos + 1) % pool.len()
    } else if pos == 0 {
        pool.len() - 1
    } else {
        pos - 1
    };
    Some(pool[next_pos].clone())
}

/// Feeds sanitized raw PTY scrollback bytes through `sheprd-terminal::Emulator`
/// to extract clean plain-text lines for previews and `sheprd-acp capture`.
pub(crate) fn render_terminal_lines(
    raw_bytes: &[u8],
    cols: u16,
    rows: u16,
    max_lines: Option<usize>,
) -> Vec<String> {
    if raw_bytes.is_empty() {
        return Vec::new();
    }
    // Strip any replay-only reset suffix (`?1049l`) before and after
    // `sanitize_replay` so active fullscreen alternate-screen apps (`vim`,
    // `less`, `htop`) render their visible screen instead of switching back to
    // the underlying primary screen.
    let raw_body = raw_bytes
        .strip_suffix(REPLAY_RESET_SUFFIX)
        .unwrap_or(raw_bytes);
    let sanitized = sanitize_replay(raw_body);
    let active_bytes = sanitized
        .strip_suffix(REPLAY_RESET_SUFFIX)
        .unwrap_or(&sanitized);
    let width = cols.clamp(20, 400);
    let height = rows.clamp(1, 200);
    let Ok(size) = Size::new(width, height) else {
        return Vec::new();
    };
    let mut emulator = Emulator::new(size, 10_000).without_images();
    emulator.feed(active_bytes);
    let text = emulator.text();
    let mut lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    if let Some(limit) = max_lines
        && lines.len() > limit
    {
        let start = lines.len() - limit;
        lines.drain(..start);
    }
    lines
}

/// Formats preview lines for a daemon chat entry in the switcher's preview pane.
pub(crate) fn format_chat_preview(chat: &ChatRecord, recent_lines: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    let (badge, _) = badge_for_chat(chat.run_state);
    lines.push(format!("Agent:   {}", chat.agent.name()));
    lines.push(format!("Status:  {badge}"));
    lines.push(format!("CWD:     {}", sanitize_display_text(&chat.cwd)));
    if let Some(reason) = &chat.blocked_reason {
        lines.push(format!("Blocked: {}", sanitize_display_text(reason)));
    }
    if let Some(tool) = &chat.last_tool {
        lines.push(format!("Tool:    {}", sanitize_display_text(tool)));
    }
    if !chat.queued_prompts.is_empty() {
        lines.push(format!("Queued:  {} prompt(s)", chat.queued_prompts.len()));
    }
    if !recent_lines.is_empty() {
        lines.push(String::new());
        lines.push("── Recent transcript ──".to_owned());
        lines.extend(recent_lines.iter().map(|l| sanitize_display_text(l)));
    }
    lines
}

/// Fast, non-spawning `.git/HEAD` branch lookup walking up parent directories.
pub(crate) fn detect_git_branch(start: &Path) -> Option<String> {
    let mut current = Some(start);
    let mut depth = 0;
    while let Some(dir) = current {
        if depth > 12 {
            break;
        }
        depth += 1;
        let dot_git = dir.join(".git");
        let head_path = if dot_git.is_dir() {
            Some(dot_git.join("HEAD"))
        } else if dot_git.is_file() {
            // Worktree `.git` file contains `gitdir: <path>`.
            read_small_utf8_file(&dot_git).and_then(|content| {
                let raw = content.trim().strip_prefix("gitdir:")?.trim();
                let resolved = Path::new(raw);
                let git_dir = if resolved.is_absolute() {
                    resolved.to_path_buf()
                } else {
                    dir.join(resolved)
                };
                Some(git_dir.join("HEAD"))
            })
        } else {
            None
        };
        if let Some(head) = head_path
            && let Some(text) = read_small_utf8_file(&head)
        {
            let trimmed = text.trim();
            if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
                let clean = sanitize_display_text(branch);
                if !clean.is_empty() {
                    return Some(clean);
                }
            }
            // Detached HEAD: take up to 7 Unicode scalar values cleanly (never
            // slicing mid-UTF-8 codepoint on untrusted `.git/HEAD` content).
            let short_sha: String = trimmed.chars().take(7).collect();
            if short_sha.chars().count() == 7 {
                let clean = sanitize_display_text(&short_sha);
                if !clean.is_empty() {
                    return Some(clean);
                }
            }
        }
        current = dir.parent();
    }
    None
}

fn read_small_utf8_file(path: &Path) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(4096).read_to_end(&mut buf).ok()?;
    String::from_utf8(buf).ok()
}

/// Strips ANSI/OSC/CSI escape sequences and control characters from untrusted
/// session metadata (directory names, git branch names, titles, labels) before
/// printing to stdout or rendering in the TUI.
pub(crate) fn sanitize_display_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some(']') => {
                    // OSC sequence: skip until BEL (`\x07`), C1 ST (`\u{009c}`), or ST (`\x1b\\`).
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' || c == '\u{009c}' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some('[') => {
                    // CSI sequence: skip until final byte `0x40..=0x7e`.
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some('P' | '^' | '_' | 'X') => {
                    // DCS / PM / APC / SOS string: skip until ST (`\x1b\\` or `\u{009c}`).
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{009c}' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        // C1 OSC (`\u{009d}`), CSI (`\u{009b}`), and DCS/SOS/PM/APC (`\u{0090}`, `\u{0098}`, `\u{009e}`, `\u{009f}`).
        if ch == '\u{009d}' {
            while let Some(c) = chars.next() {
                if c == '\x07' || c == '\u{009c}' {
                    break;
                }
                if c == '\x1b' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        if ch == '\u{009b}' {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
            continue;
        }
        if matches!(ch, '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}') {
            while let Some(c) = chars.next() {
                if c == '\u{009c}' {
                    break;
                }
                if c == '\x1b' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

pub(crate) fn folder_basename(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(sanitize_display_text)
        .filter(|name| !name.is_empty())
}

pub(crate) fn compact_path(path: &str) -> String {
    if let Some(home) = std::env::home_dir()
        && let Some(home_str) = home.to_str()
        && let Some(rest) = path.strip_prefix(home_str)
    {
        return if rest.is_empty() {
            "~".to_owned()
        } else {
            format!("~{rest}")
        };
    }
    path.to_owned()
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
