//! A made-up chat: what `sheprd-acp` would serve for an agent, with no
//! agent behind it. It keeps a real transcript, changes it with the
//! protocol's own reducer, and serves the attach wire on the agent's
//! endpoint socket, so the app's chat view runs as it would for a real one.
//! A prompt the person types gets a scripted reply streamed in chunks; a
//! permission the agent asks for waits for their answer. What either would
//! have done goes to the journal.

mod content;
pub(crate) mod tasks;

use crate::{
    journal::{Effect, Journal},
    script::{Changed, Line, Style},
};
use sheprd_chat_protocol::{
    Activity, ActivityKind, ActivityState, Change, ClientMessage, Command, CommandId, Cursor,
    Entry, EntryId, EntryKind, NoticeLevel, Permission, PermissionId, PermissionKind,
    PermissionOption, PlanEntry, ServerMessage, Status, Tokens, Tool, ToolContent, ToolKind,
    ToolStatus, Transcript, Turn, TurnEnd, TurnSummary, VERSION,
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{SyncSender, TrySendError, sync_channel},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) use content::Story;

/// Messages queued for one attached client before new ones are dropped.
const OUTBOX: usize = 1024;
/// Words a streamed reply grows by each clock tick.
const WORDS_PER_TICK: usize = 9;

pub(crate) type Shared = Arc<Mutex<Chat>>;

pub(crate) fn lock(chat: &Shared) -> MutexGuard<'_, Chat> {
    chat.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One step of a scripted turn.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// Reasoning, streamed.
    Think(&'static str),
    /// A tool call that runs for a tick, then shows what it found or did.
    Tool {
        kind: ToolKind,
        title: &'static str,
        content: Vec<ToolContent>,
    },
    /// The agent asks before running `title`, and waits for the answer.
    Ask { title: &'static str },
    /// The answer, streamed.
    Say(&'static str),
    /// The plan the agent follows, as it stands now.
    Plan(Vec<(&'static str, sheprd_chat_protocol::PlanStatus)>),
    /// A sub-agent or background shell starts, and runs until
    /// [`Step::Finish`] names its `call` or the turn ends.
    Spawn {
        call: &'static str,
        kind: ActivityKind,
        label: &'static str,
        detail: Option<&'static str>,
    },
    /// What [`Step::Spawn`] started as `call` ends well.
    Finish { call: &'static str },
    /// A change shown at once, such as a pull request or a side panel.
    Show(Box<Change>),
}

/// A step under way.
#[derive(Debug)]
enum Doing {
    /// Streaming `rest` into entry `id`.
    Streaming {
        id: EntryId,
        rest: VecDeque<&'static str>,
    },
    /// Tool `id` runs; it completes on the next tick.
    Running {
        entry: Entry,
        content: Vec<ToolContent>,
    },
    /// Waiting for the person to answer permission `id`.
    Asking { id: PermissionId },
}

impl std::fmt::Debug for Chat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Chat")
            .field("address", &self.address)
            .field("story", &self.story)
            .field("clients", &self.clients.len())
            .finish_non_exhaustive()
    }
}

/// A made-up chat and the clients attached to it.
pub(crate) struct Chat {
    host: String,
    address: String,
    journal: Journal,
    transcript: Transcript,
    cursor: Cursor,
    clients: Vec<SyncSender<ServerMessage>>,
    next_entry: u64,
    next_permission: u64,
    story: Story,
    /// Steps left in the running turn.
    steps: VecDeque<Step>,
    doing: Option<Doing>,
    turn_started: u64,
    /// Whether a turn ended that nobody has followed up on.
    finished: bool,
    /// Words streamed per clock tick (from `--tps`).
    words_per_tick: usize,
    /// The status the terminal last reported, so a change made between
    /// ticks, such as a prompt, is reported on the next one.
    reported: serde_json::Value,
}

impl Chat {
    /// A chat that opens on `story`'s earlier conversation, and plays its
    /// opening turn when `working`.
    pub(crate) fn new(
        host: &str,
        address: &str,
        journal: Journal,
        story: Story,
        working: bool,
    ) -> Self {
        let mut chat = Self {
            host: host.to_owned(),
            address: address.to_owned(),
            journal,
            transcript: Transcript::new(story.agent()),
            cursor: Cursor::new_epoch(),
            clients: Vec::new(),
            next_entry: 1,
            next_permission: 1,
            story,
            steps: VecDeque::new(),
            doing: None,
            turn_started: 0,
            finished: false,
            words_per_tick: WORDS_PER_TICK,
            reported: serde_json::Value::Null,
        };
        for (prompt, steps) in chat.story.history() {
            chat.user(&prompt);
            for step in steps {
                chat.instant(step);
            }
            chat.end_turn(TurnEnd::Done);
        }
        chat.finished = !working;
        chat.apply(Change::Status {
            status: Status::Idle,
        });
        chat.reported = chat.status();
        if working {
            let (prompt, steps) = chat.story.opening();
            chat.user(&prompt);
            chat.begin(steps);
        }
        chat
    }

    /// The reported app identifier (e.g. `"claude"`, `"codex"`).
    pub(crate) fn app(&self) -> &str {
        self.story.app()
    }

    /// Sets how many words stream per 500 ms tick.
    pub(crate) fn set_words_per_tick(&mut self, words: usize) {
        self.words_per_tick = words.max(1);
    }

    fn resolve_pending_permissions(&mut self) {
        for permission in self.transcript.permissions.clone() {
            self.apply(Change::PermissionResolved { id: permission.id });
        }
    }

    /// Forces the chat into `state` (for `sheprd demo set`), keeping the chat
    /// transcript and terminal status synchronized.
    pub(crate) fn set_state(&mut self, state: crate::spec::AgentState) {
        match state {
            crate::spec::AgentState::Working => {
                self.resolve_pending_permissions();
                if matches!(self.doing, Some(Doing::Asking { .. })) {
                    self.doing = None;
                }
                if self.turn_started == 0 {
                    let (_, steps) = self.story.opening();
                    self.begin(steps);
                } else {
                    if self.doing.is_none() && self.steps.is_empty() {
                        self.steps = self.story.opening().1.into();
                    }
                    if self.transcript.status != Status::Working {
                        self.apply(Change::Status {
                            status: Status::Working,
                        });
                    }
                }
            }
            crate::spec::AgentState::Blocked => {
                self.finished = false;
                if self.turn_started == 0 {
                    let (prompt, steps) = self.story.opening();
                    self.user(&prompt);
                    self.begin(steps);
                } else {
                    if self.steps.is_empty() {
                        self.steps.push_back(Step::Say(
                            "Permission granted — verification command succeeded.",
                        ));
                    }
                    if self.transcript.status != Status::Working {
                        self.apply(Change::Status {
                            status: Status::Working,
                        });
                    }
                }
                if !matches!(self.doing, Some(Doing::Asking { .. })) {
                    self.start(Step::Ask {
                        title: "Run verification command in sandbox",
                    });
                }
            }
            crate::spec::AgentState::Done => {
                self.resolve_pending_permissions();
                if self.turn_started > 0 {
                    self.end_turn(TurnEnd::Done);
                } else {
                    self.doing = None;
                    self.steps.clear();
                    self.finished = true;
                    if self.transcript.turn.is_some() {
                        self.apply(Change::Turn { turn: None });
                    }
                    if self.transcript.status != Status::Idle {
                        self.apply(Change::Status {
                            status: Status::Idle,
                        });
                    }
                }
            }
            crate::spec::AgentState::Idle => {
                self.resolve_pending_permissions();
                if self.turn_started > 0 {
                    self.end_turn(TurnEnd::Cancelled);
                } else {
                    self.doing = None;
                    self.steps.clear();
                    if self.transcript.turn.is_some() {
                        self.apply(Change::Turn { turn: None });
                    }
                    if self.transcript.status != Status::Idle {
                        self.apply(Change::Status {
                            status: Status::Idle,
                        });
                    }
                }
                self.finished = false;
            }
            crate::spec::AgentState::Failed => {
                self.resolve_pending_permissions();
                if self.turn_started > 0 {
                    self.end_turn(TurnEnd::Failed);
                } else {
                    self.doing = None;
                    self.steps.clear();
                    if self.transcript.turn.is_some() {
                        self.apply(Change::Turn { turn: None });
                    }
                }
                self.finished = false;
                self.apply(Change::Status {
                    status: Status::Failed {
                        message: "Turn failed".to_owned(),
                        restarts: false,
                    },
                });
            }
        }
        self.reported = self.status();
    }

    /// The OSC 7501 status the agent's terminal reports: derived directly from
    /// the transcript and active turn so chat and sidebar views always agree.
    pub(crate) fn status(&self) -> serde_json::Value {
        let app = self.story.app();
        let title = self.story.title();
        if matches!(self.transcript.status, Status::Failed { .. }) {
            return serde_json::json!({
                "app": app, "state": "error", "msg": "Turn failed", "title": title,
            });
        }
        match &self.doing {
            Some(Doing::Asking { .. }) => serde_json::json!({
                "app": app, "state": "blocked", "kind": "permission",
                "msg": "Waiting for permission", "title": title,
            }),
            Some(_) => {
                serde_json::json!({"app": app, "state": "working", "msg": "", "title": title})
            }
            None if self.turn_started > 0 => {
                serde_json::json!({"app": app, "state": "working", "msg": "", "title": title})
            }
            None if self.finished => {
                serde_json::json!({"app": app, "state": "done", "msg": "Finished", "title": title})
            }
            None => serde_json::json!({"app": app, "state": "idle", "msg": "", "title": title}),
        }
    }

    /// The pane's own text view of the conversation, newest last.
    pub(crate) fn lines(&self) -> Vec<Line> {
        let mut lines = vec![Line::new(
            Style::Accent,
            format!(" {} · chat · sheprd-acp", self.transcript.agent),
        )];
        for entry in &self.transcript.entries {
            let (style, prefix, text) = match &entry.kind {
                EntryKind::User { text, .. } => (Style::Bold, " > ", text.as_str()),
                EntryKind::Agent { text } => (Style::Plain, "   ", text.as_str()),
                EntryKind::Thought { text } => (Style::Dim, "   ", text.as_str()),
                EntryKind::Tool(tool) => (Style::Accent, " ● ", tool.title.as_str()),
                EntryKind::Turn(_) => (Style::Dim, "   ", "─"),
                _ => continue,
            };
            for line in text.lines() {
                lines.push(Line::new(style, format!("{prefix}{line}")));
            }
        }
        for permission in &self.transcript.permissions {
            lines.push(Line::new(
                Style::Warn,
                format!(" Allow {}?", permission.title),
            ));
        }
        lines
    }

    /// One clock tick: the running step moves on.
    pub(crate) fn tick(&mut self) -> Changed {
        match self.doing.take() {
            Some(Doing::Streaming { id, mut rest }) => {
                let words = self.words_per_tick;
                let chunk: Vec<_> = (0..words).filter_map(|_| rest.pop_front()).collect();
                if !chunk.is_empty() {
                    self.apply(Change::Append {
                        id,
                        text: chunk.concat(),
                    });
                }
                if !rest.is_empty() {
                    self.doing = Some(Doing::Streaming { id, rest });
                }
            }
            Some(Doing::Running { mut entry, content }) => {
                if let EntryKind::Tool(tool) = &mut entry.kind {
                    tool.status = ToolStatus::Completed;
                    tool.content = content;
                }
                self.apply(Change::Replace { entry });
            }
            asking @ Some(Doing::Asking { .. }) => self.doing = asking,
            None => {}
        }
        if self.doing.is_none() && self.turn_started > 0 {
            match self.steps.pop_front() {
                Some(step) => self.start(step),
                None => self.end_turn(TurnEnd::Done),
            }
        }
        let status = self.status();
        if status == self.reported {
            Changed::Screen
        } else {
            self.reported = status;
            Changed::Status
        }
    }

    /// Text the terminal was sent, as `terminal.send` gives it: a prompt.
    pub(crate) fn prompt(&mut self, text: &str) {
        self.user(text);
        let steps = self.story.reply(text);
        if self.turn_started > 0 {
            self.steps.extend(steps);
        } else {
            self.begin(steps);
        }
    }

    fn entry_id(&mut self) -> EntryId {
        let id = EntryId(self.next_entry);
        self.next_entry += 1;
        id
    }

    fn push(&mut self, kind: EntryKind) -> EntryId {
        let id = self.entry_id();
        self.apply(Change::Push {
            entry: Entry { id, kind },
        });
        id
    }

    fn user(&mut self, text: &str) {
        self.push(EntryKind::User {
            text: text.to_owned(),
            files: 0,
            note: None,
            guest: None,
        });
    }

    /// A step done at once, for the conversation before the demo began.
    fn instant(&mut self, step: Step) {
        match step {
            Step::Think(text) => {
                self.push(EntryKind::Thought {
                    text: text.to_owned(),
                });
            }
            Step::Say(text) => {
                self.push(EntryKind::Agent {
                    text: text.to_owned(),
                });
            }
            Step::Tool {
                kind,
                title,
                content,
            } => {
                let id = self.next_entry;
                self.push(EntryKind::Tool(tool(
                    id,
                    kind,
                    title,
                    ToolStatus::Completed,
                    content,
                )));
            }
            Step::Plan(plan) => self.apply(Change::Plan {
                plan: plan_entries(&plan),
            }),
            Step::Show(change) => self.apply(*change),
            Step::Ask { .. } | Step::Spawn { .. } | Step::Finish { .. } => {}
        }
    }

    /// Ends the running activities `which` picks, with their cards.
    fn finish(&mut self, which: impl Fn(&Activity) -> bool, state: ActivityState) {
        let ended: Vec<_> = self
            .transcript
            .activities
            .iter()
            .filter(|activity| activity.is_running() && which(activity))
            .cloned()
            .collect();
        for mut activity in ended {
            let card = self.transcript.entries.iter().find(|entry| {
                matches!(&entry.kind, EntryKind::Tool(tool) if tool.call_id == activity.call_id)
            });
            if let Some(mut entry) = card.cloned() {
                if let EntryKind::Tool(tool) = &mut entry.kind {
                    tool.status = ToolStatus::Completed;
                }
                self.apply(Change::Replace { entry });
            }
            activity.detail = None;
            activity.finished_ms = Some(now_ms());
            activity.state = state;
            self.apply(Change::Activity { activity });
        }
    }

    /// Starts a turn of `steps`.
    fn begin(&mut self, steps: Vec<Step>) {
        self.finished = false;
        self.turn_started = now_ms();
        self.steps = steps.into();
        self.apply(Change::Status {
            status: Status::Working,
        });
        self.apply(Change::Turn {
            turn: Some(Turn {
                started_ms: self.turn_started,
            }),
        });
    }

    fn start(&mut self, step: Step) {
        match step {
            Step::Think(text) | Step::Say(text) => {
                let mut words: VecDeque<&'static str> = text.split_inclusive(' ').collect();
                let first = words.pop_front().unwrap_or_default().to_owned();
                let kind = if matches!(step, Step::Think(_)) {
                    EntryKind::Thought { text: first }
                } else {
                    EntryKind::Agent { text: first }
                };
                let id = self.push(kind);
                self.doing = Some(Doing::Streaming { id, rest: words });
            }
            Step::Tool {
                kind,
                title,
                content,
            } => {
                let id = self.entry_id();
                let entry = Entry {
                    id,
                    kind: EntryKind::Tool(tool(
                        id.0,
                        kind,
                        title,
                        ToolStatus::InProgress,
                        Vec::new(),
                    )),
                };
                self.apply(Change::Push {
                    entry: entry.clone(),
                });
                self.doing = Some(Doing::Running { entry, content });
            }
            Step::Ask { title } => {
                let id = PermissionId(self.next_permission);
                self.next_permission += 1;
                let option = |id: &str, kind, name: &str| PermissionOption {
                    id: id.to_owned(),
                    kind,
                    name: name.to_owned(),
                };
                self.apply(Change::PermissionAsked {
                    permission: Permission {
                        call_id: None,
                        id,
                        options: vec![
                            option("allow", PermissionKind::AllowOnce, "Allow"),
                            option("always", PermissionKind::AllowAlways, "Always allow"),
                            option("reject", PermissionKind::RejectOnce, "Reject"),
                        ],
                        question: None,
                        guest: None,
                        title: title.to_owned(),
                    },
                });
                self.doing = Some(Doing::Asking { id });
            }
            Step::Plan(plan) => self.apply(Change::Plan {
                plan: plan_entries(&plan),
            }),
            Step::Spawn {
                call,
                kind,
                label,
                detail,
            } => {
                let shown = if kind == ActivityKind::Subagent {
                    ToolKind::Subagent
                } else {
                    ToolKind::Execute
                };
                let mut card = tool(0, shown, label, ToolStatus::InProgress, Vec::new());
                // A script can play again, so each start has an id of its own.
                let call_id = format!("{call}-{}", self.next_entry);
                card.call_id.clone_from(&call_id);
                self.push(EntryKind::Tool(card));
                self.apply(Change::Activity {
                    activity: Activity {
                        call_id,
                        detail: detail.map(str::to_owned),
                        finished_ms: None,
                        kind,
                        label: label.to_owned(),
                        started_ms: now_ms(),
                        state: ActivityState::Running,
                        stoppable: false,
                    },
                });
            }
            Step::Finish { call } => {
                let started = |activity: &Activity| {
                    let id = activity.call_id.rsplit_once('-');
                    id.is_some_and(|(name, _)| name == call)
                };
                self.finish(started, ActivityState::Finished);
            }
            Step::Show(change) => self.apply(*change),
        }
    }

    fn end_turn(&mut self, end: TurnEnd) {
        self.finish(|_| true, ActivityState::Killed);
        let ended = now_ms();
        let duration = if self.turn_started > 0 {
            ended.saturating_sub(self.turn_started)
        } else {
            47_000
        };
        let output = 1_800 + (self.next_entry % 7) * 350;
        self.push(EntryKind::Turn(TurnSummary {
            patch: None,
            duration_ms: duration,
            ended_ms: Some(ended),
            end,
            tokens: Some(Tokens {
                cached: 18_000,
                input: 24_000,
                output,
                thought: 900,
                total: 42_900 + output,
            }),
        }));
        self.apply(Change::Turn { turn: None });
        self.apply(Change::Status {
            status: Status::Idle,
        });
        self.turn_started = 0;
        self.steps.clear();
        self.doing = None;
        self.finished = true;
    }

    /// Applies `change` here and sends it to every attached client.
    fn apply(&mut self, change: Change) {
        if let Err(error) = self.transcript.apply(&change) {
            tracing::warn!(%error, "A demo chat change did not apply");
            return;
        }
        self.cursor.seq += 1;
        let message = ServerMessage::Change {
            change,
            cursor: self.cursor,
        };
        self.clients
            .retain(|client| match client.try_send(message.clone()) {
                Ok(()) => true,
                // A client too far behind is dropped; it reconnects for a
                // snapshot, as it would from a real chat.
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            });
    }

    /// Attaches a client: its greeting, then the whole transcript.
    fn attach(&mut self, out: SyncSender<ServerMessage>) {
        let greeting = [
            ServerMessage::Welcome {
                agent: self.story.app().to_owned(),
                pane: None,
                version: VERSION,
            },
            ServerMessage::Snapshot {
                cursor: self.cursor,
                transcript: Box::new(self.transcript.clone()),
            },
        ];
        if greeting
            .into_iter()
            .all(|message| out.try_send(message).is_ok())
        {
            self.clients.push(out);
        }
    }

    /// Answers one command; what it would have done goes to the journal.
    fn command(&mut self, id: CommandId, command: Command) -> ServerMessage {
        let agent = self.transcript.agent.clone();
        let journal = self.journal.clone();
        let (host, address) = (self.host.clone(), self.address.clone());
        let record = |effect, detail: String| journal.record(effect, &host, Some(&address), detail);
        match command {
            Command::Prompt { text, .. } => {
                record(Effect::Send, format!("Would have sent {text:?} to {agent}"));
                self.prompt(&text);
            }
            Command::Answer { option, permission } => {
                record(
                    Effect::Answer,
                    format!("Would have answered {option:?} to {agent}'s permission request"),
                );
                if matches!(self.doing, Some(Doing::Asking { id }) if id == permission) {
                    self.apply(Change::PermissionResolved { id: permission });
                    self.doing = None;
                    if option == "reject" {
                        self.steps.clear();
                        self.steps.push_back(Step::Say(
                            "Understood, I won't run it. Tell me how you'd like to continue.",
                        ));
                    }
                    if self.turn_started == 0 {
                        self.turn_started = now_ms();
                    }
                }
            }
            Command::Cancel => {
                record(Effect::Cancel, format!("Would have stopped {agent}'s turn"));
                if self.turn_started > 0 {
                    for permission in self.transcript.permissions.clone() {
                        self.apply(Change::PermissionResolved { id: permission.id });
                    }
                    self.push(EntryKind::Notice {
                        answers: Vec::new(),
                        details: None,
                        level: NoticeLevel::Info,
                        text: "Stopped".to_owned(),
                    });
                    self.end_turn(TurnEnd::Cancelled);
                }
            }
            Command::SetAutoAccept { on } => {
                record(
                    Effect::Setting,
                    format!("Would have set {agent}'s auto-accept {on}"),
                );
                self.apply(Change::AutoAccept { on });
            }
            Command::SetMode { id: mode } => {
                record(
                    Effect::Setting,
                    format!("Would have switched {agent} to mode {mode}"),
                );
            }
            Command::SetOption { id: option, .. } => {
                record(
                    Effect::Setting,
                    format!("Would have changed {agent}'s {option}"),
                );
            }
            Command::SetDraft { .. } | Command::LoadHistory { .. } => {}
            _ => {
                return ServerMessage::Ack {
                    id,
                    rejected: Some(sheprd_chat_protocol::Rejection::Unsupported),
                };
            }
        }
        ServerMessage::Ack { id, rejected: None }
    }
}

fn tool(
    id: u64,
    kind: ToolKind,
    title: &str,
    status: ToolStatus,
    content: Vec<ToolContent>,
) -> Tool {
    Tool {
        call_id: format!("demo-{id}"),
        content,
        kind,
        locations: Vec::new(),
        parent: None,
        started_ms: None,
        status,
        title: title.to_owned(),
    }
}

fn plan_entries(plan: &[(&str, sheprd_chat_protocol::PlanStatus)]) -> Vec<PlanEntry> {
    plan.iter()
        .map(|(content, status)| PlanEntry {
            content: (*content).to_owned(),
            priority: sheprd_chat_protocol::PlanPriority::Medium,
            status: *status,
        })
        .collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Serves one attached client until it hangs up.
#[cfg(unix)]
pub(crate) fn serve(chat: &Shared, stream: std::os::unix::net::UnixStream) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = std::io::BufReader::new(stream);
    let Ok(Some(ClientMessage::Hello { client, .. })) =
        sheprd_chat_protocol::read_frame::<_, ClientMessage>(&mut reader)
    else {
        return;
    };
    tracing::debug!(?client, "Demo chat client attached");
    let (out, queue) = sync_channel::<ServerMessage>(OUTBOX);
    let replies = out.clone();
    lock(chat).attach(out);
    let spawned = std::thread::Builder::new()
        .name("demo-chat-writer".into())
        .spawn(move || {
            while let Ok(message) = queue.recv() {
                if sheprd_chat_protocol::write_frame(&mut writer, &message).is_err() {
                    return;
                }
            }
        });
    if spawned.is_err() {
        return;
    }
    while let Ok(Some(message)) = sheprd_chat_protocol::read_frame::<_, ClientMessage>(&mut reader)
    {
        if let ClientMessage::Command { command, id } = message {
            let answer = lock(chat).command(id, command);
            if replies.try_send(answer).is_err() {
                return;
            }
        }
    }
}

/// Listens for clients of `chat` at `socket`.
#[cfg(unix)]
pub(crate) fn listen(chat: Shared, socket: &std::path::Path) -> Result<(), crate::Error> {
    if let Some(parent) = socket.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let listener = std::os::unix::net::UnixListener::bind(socket)?;
    std::thread::Builder::new()
        .name("demo-chat-listener".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let chat = Arc::clone(&chat);
                let spawned = std::thread::Builder::new()
                    .name("demo-chat-conn".into())
                    .spawn(move || serve(&chat, stream));
                if let Err(error) = spawned {
                    tracing::warn!(%error, "Could not serve a demo chat client");
                }
            }
        })?;
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn listen(_chat: Shared, _socket: &std::path::Path) -> Result<(), crate::Error> {
    Err(crate::Error::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays the turn under way to its end, and returns how many activities
    /// ran at once.
    fn play(chat: &mut Chat) -> usize {
        let mut most = 0;
        for _ in 0..200 {
            chat.tick();
            let running = chat.transcript.activities.iter();
            most = most.max(running.filter(|activity| activity.is_running()).count());
            if chat.turn_started == 0 {
                break;
            }
        }
        assert_eq!(chat.turn_started, 0, "the turn ends");
        most
    }

    fn assert_nothing_runs(chat: &Chat) {
        let transcript = &chat.transcript;
        assert!(transcript.activities.iter().all(|one| !one.is_running()));
        assert!(transcript.entries.iter().all(|entry| {
            !matches!(&entry.kind, EntryKind::Tool(tool) if tool.status == ToolStatus::InProgress)
        }));
    }

    fn rate_limits() -> Chat {
        Chat::new(
            "demo-studio",
            "t1",
            Journal::default(),
            Story::RateLimits,
            true,
        )
    }

    #[test]
    fn the_rate_limits_turn_fills_the_side_rail_and_leaves_nothing_running() {
        let mut chat = rate_limits();
        assert_eq!(play(&mut chat), 3, "two sub-agents and a shell run at once");
        assert_nothing_runs(&chat);
        assert_eq!(chat.transcript.activities.len(), 3);
        assert_eq!(chat.transcript.pull_requests.len(), 1);
        assert_eq!(chat.transcript.rail_panels.len(), 1);
    }

    #[test]
    fn a_replayed_turn_ends_its_own_cards() {
        let mut chat = rate_limits();
        play(&mut chat);
        chat.set_state(crate::spec::AgentState::Working);
        assert_eq!(play(&mut chat), 3, "the replay starts its own activities");
        assert_nothing_runs(&chat);
        assert_eq!(chat.transcript.activities.len(), 6);
    }
}
