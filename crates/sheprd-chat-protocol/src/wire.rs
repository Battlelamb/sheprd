//! Messages between the chat program and an attached client.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    Agent, Attachment, Change, MAX_ATTACHMENTS, OptionValue, Origin, PermissionId, Transcript,
};

/// The attach protocol version; a client and program must agree exactly.
pub const VERSION: u32 = 1;

/// Additions to [`VERSION`] a client declares it reads in its greeting:
/// 1 is `Change::Activity`, 2 is `Change::Harnesses`, 3 is
/// `Change::PullRequest`, 4 is `Change::Brief`, 5 is threads:
/// `Change::Thread`, `Transcript::thread`, and `EntryKind::Handoff`, 6 is
/// guests: `Permission::guest`, `EntryKind::User::guest`, and
/// `Queued::guest`, 7 is drafts: `Change::Draft` and `Transcript::draft`,
/// 8 is history pagination: `Command::LoadHistory` and
/// `ServerMessage::History`, 9 is interactive agent sign-in: `Change::Auth`,
/// `Transcript::auth`, `Command::StartAuth`, `Command::SubmitAuthCode`, and
/// `Command::CancelAuth`, 10 is agent-authored right-sidebar panels:
/// `Transcript::rail_panels`, `Change::RailPanelUpsert`,
/// `Change::RailPanelRemove`, `Command::UpsertRailPanel`, and
/// `Command::RemoveRailPanel`, 11 is worktree-scoped right-sidebar panels:
/// `Transcript::worktree_rail_panels`, `Change::WorktreeRailPanels`,
/// `Command::UpsertWorktreeRailPanel`, and `Command::RemoveWorktreeRailPanel`,
/// 12 is `PullRequestAction::Viewed`: pull requests the agent only read,
/// 13 is the conversation's outline: `Command::LoadOutline` and
/// `ServerMessage::Outline`, 14 is `Command::Restart` and `restarts` on a
/// failed status, 15 is live rail buttons: `RailButton::when` and
/// `RailAction::MergePullRequest`, 16 is entry-level delta snapshots:
/// `ServerMessage::DeltaSnapshot`, 17 is `Command::ShowComponent`.
/// A program sends a client of an earlier revision
/// only what that client can decode; it names a guest's words in their text.
/// Revision 18 adds the optional inbox and conditional inbox edits.
/// Revision 19 adds rail tabs: `Transcript::rail_tabs`, `Change::RailTabWrite`,
/// `Change::RailTabClose`, `Change::RailTabReopen`, `Change::RailTabsOn`,
/// `Command::WriteRailTab`, `Command::LoadRailTab`, `Command::CloseRailTab`,
/// `Command::ReopenRailTab`, `Command::SetRailTabs`, and
/// `ServerMessage::RailTabSource`.
pub const REVISION: u32 = 19;

/// The longest prompt a client may send, in bytes.
pub const MAX_PROMPT_SIZE: usize = 256 * 1024;

/// A position in one run's change stream.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct Cursor {
    /// Changes whenever the program starts or reloads its session.
    pub epoch: Uuid,
    /// The number of changes applied since the epoch began.
    pub seq: u64,
}

impl Cursor {
    /// The start of a new epoch: a history no earlier cursor belongs to, so
    /// every client replaces what it holds rather than merging into it.
    pub fn new_epoch() -> Self {
        Self {
            epoch: Uuid::new_v4(),
            seq: 0,
        }
    }
}

/// A client's identity for one command, kept across reconnects so a resend is
/// recognised.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CommandId(pub Uuid);

impl CommandId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// Sheprd.
    Gui,
    /// A command-line client, such as a script.
    Cli,
    /// The remote control daemon, on behalf of paired phones.
    Remote,
    /// Remote control with inbox updates at the legacy phone entry revision.
    RemoteInbox,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ClientMessage {
    /// The first message on a connection.
    Hello {
        client: ClientKind,
        /// The [`REVISION`] this client reads; 0 from clients that predate
        /// revisions.
        #[serde(default)]
        revision: u32,
        /// The last cursor this client applied, to resume without a snapshot.
        #[serde(default)]
        since: Option<Cursor>,
        version: u32,
        /// Drafts are sent to this client whatever its revision: the
        /// remote control daemon reads them for the phones that ask.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        drafts: bool,
        /// Interactive agent authentication prompts (`Change::Auth` and
        /// `Transcript::auth`) are sent to this client whatever its revision:
        /// the remote control daemon reads them for phones that ask.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        auth: bool,
        /// Pull requests the agent only read are sent to this client whatever
        /// its revision: the remote control daemon shows them on phones.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        viewed: bool,
        /// Maximum number of most-recent entries to send in an initial
        /// `ServerMessage::Snapshot`; 0 (the default) sends the full
        /// in-memory transcript.
        #[serde(default, skip_serializing_if = "is_zero_u32")]
        initial_tail: u32,
        /// Whether this client accepts lazy content-addressed image references
        /// (empty `Image::data` with `Image::id`) and fetches image payloads
        /// on demand with [`Command::LoadMedia`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lazy_media: bool,
    },
    Command {
        command: Command,
        id: CommandId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "command")]
pub enum Command {
    /// Issued only over the chosen local attach socket. An older program
    /// must reject this instead of accepting an unguarded prompt.
    BoundPrompt {
        endpoint: crate::EndpointId,
        key: String,
        idle_only: bool,
        text: String,
    },
    /// Only sent to a program advertising Transcript::prompt_delivery_v1.
    /// A distinct command prevents older programs ignoring the guard.
    DeliverPrompt {
        target: Box<DeliveryTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        draft_editor: Option<crate::EditorId>,
        text: String,
        attachments: Vec<Attachment>,
        origin: Origin,
    },
    /// Reconcile the host's private handoff decision on the session writer.
    SyncHandoff {
        thread: crate::thread::ThreadId,
        locked: bool,
    },
    Inbox {
        edit: crate::inbox::Edit,
    },
    /// Sends a prompt now, or queues it behind the running turn.
    Prompt {
        text: String,
        /// Files sent with it, at most [`MAX_ATTACHMENTS`].
        #[serde(default)]
        attachments: Vec<Attachment>,
        /// Where it was typed; none from clients that predate origins.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<Origin>,
    },
    /// Relays a guest's prompt: someone other than the person, named by
    /// the tool that relays it. It waits as a permission request until the
    /// person allows or denies it, and its `Ack` comes only then: none, or
    /// [`Rejection::Denied`]. A connection that sends one may from then on
    /// send only these; any other command is refused with
    /// [`Rejection::GuestOnly`]. Programs before guests refuse it with
    /// [`Rejection::Unsupported`]. See `docs/chat-guests.md`.
    GuestPrompt {
        text: String,
        guest: crate::Guest,
    },
    /// Ends the running turn and declines its pending permission requests.
    /// Queued prompts stay, held until sent now or withdrawn.
    Cancel,
    Answer {
        option: String,
        permission: PermissionId,
    },
    /// Answers a permission request that carries a [`Question`](crate::Question):
    /// option labels, or the person's own words, one unless it takes several.
    AnswerQuestion {
        answers: Vec<String>,
        permission: PermissionId,
    },
    SetMode {
        id: String,
    },
    /// Changes a setting, such as the model or the thinking level.
    SetOption {
        id: String,
        value: OptionValue,
    },
    /// Replace a still-waiting row. Only retain attachments by their original
    /// indices. On the phone API new attachments must be upload IDs.
    EditQueued {
        id: CommandId,
        edit_token: CommandId,
        text: String,
        keep: Vec<usize>,
        attachments: Vec<Attachment>,
    },
    /// Explicitly submit a custom answer with one staged document.
    AnswerWithFile {
        permission: PermissionId,
        file_token: CommandId,
        text: String,
        attachment: Attachment,
    },
    /// Withdraws a queued prompt before it is sent.
    Unqueue {
        id: CommandId,
    },
    /// Sends a queued prompt ahead of the others: into the running turn when
    /// the agent steers, else in place of it, as the turn is stopped.
    SendNow {
        id: CommandId,
    },
    /// Answers permission requests with their allow option from now on,
    /// including those waiting, or goes back to asking.
    SetAutoAccept {
        on: bool,
    },
    /// Opt this connection into virtual pods until disabled or detached.
    /// Older programs acknowledge the unknown command as unsupported.
    SetVirtualPods {
        on: bool,
    },
    /// Ends one running sub-agent or background shell the agent marked
    /// stoppable, leaving the turn and everything else running.
    StopActivity {
        call_id: String,
    },
    /// Runs another agent in the chat, in place of the one it runs, while
    /// the transcript's `harnesses` offers it.
    SetAgent {
        agent: Agent,
    },
    /// Switches the chat to another built-in agent, optionally scheduling the
    /// switch for when the current turn ends (`when_idle`) and/or selecting
    /// `model` (by id or display name) once the session is ready.
    SwitchAgent {
        agent: Agent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        when_idle: bool,
    },
    /// Lists a pull request the agent worked on, by its GitHub address, as
    /// `sheprd chat pr add` asks for one changed without `gh`.
    AddPullRequest {
        url: String,
    },
    /// A chat this one delegated work to finished, asks, or failed. Sent
    /// only over the local attach socket; programs before it refuse it as
    /// [`Rejection::Unsupported`].
    ReportWorker {
        report: Box<crate::WorkerReport>,
    },
    /// Watches the pull request at `url` and wakes the agent when its checks
    /// fail or finish, a review or comment arrives, or it merges or closes
    /// ([`crate::watch`]); `each` also wakes it for every check that passes.
    /// Programs before it refuse it as [`Rejection::Unsupported`].
    WatchPullRequest {
        url: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        each: bool,
    },
    /// Stops watching the pull request at `url`, or every one when `None`.
    /// A stopped pull request is not watched again when the agent pushes to it.
    UnwatchPullRequest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Keeps what a composer holds and has not sent as the chat's draft,
    /// for every client to show; empty text clears it. Refused with
    /// [`Rejection::PromptTooLong`] beyond [`MAX_PROMPT_SIZE`].
    SetDraft {
        text: String,
        editor: crate::EditorId,
    },
    /// Requests a page of older entries strictly before `before` from the
    /// chat's kept on-disk thread (revision 8) or in-memory transcript.
    LoadHistory {
        before: crate::EntryId,
        /// Maximum entries requested; 0 asks for the server's default page size.
        #[serde(default)]
        limit: u32,
    },
    /// Requests the full image payload for a content-addressed lazy image
    /// reference (`Hello::lazy_media`).
    LoadMedia {
        id: String,
    },
    /// Requests every prompt strictly before `before` in the chat's kept
    /// on-disk thread, one line each, without loading its entries
    /// (revision 13).
    LoadOutline {
        before: crate::EntryId,
    },
    /// Starts an interactive agent sign-in flow (revision 9).
    StartAuth {
        method_id: String,
    },
    /// Submits an authorization code, callback URL, or API key to an in-flight
    /// agent sign-in flow (revision 9).
    SubmitAuthCode {
        value: String,
    },
    /// Cancels an in-flight agent sign-in flow (revision 9).
    CancelAuth,
    /// Adds or replaces an agent-authored panel in the chat right sidebar (revision 10).
    UpsertRailPanel {
        panel: Box<crate::RailPanel>,
    },
    /// Removes an agent-authored panel from the chat right sidebar by id (revision 10).
    RemoveRailPanel {
        id: String,
    },
    /// Adds or replaces a worktree-scoped panel shared across every chat in the
    /// same worktree (revision 11).
    UpsertWorktreeRailPanel {
        panel: Box<crate::WorktreeRailPanel>,
    },
    /// Removes a worktree-scoped panel by id (revision 11).
    RemoveWorktreeRailPanel {
        id: String,
    },
    /// Shows a Luau component the agent wrote as a message of its own, or
    /// updates the one it showed as `id` since the last prompt (revision 15).
    ShowComponent {
        id: String,
        source: String,
    },
    /// Publishes tab `id` from the file the agent wrote
    /// ([`crate::rail_tab::file`]) under `title`: a new version when its
    /// source changed (revision 19).
    WriteRailTab {
        id: String,
        title: String,
    },
    /// Asks for tab `id`'s current source, answered with
    /// [`ServerMessage::RailTabSource`] to this client only (revision 19).
    LoadRailTab {
        id: String,
    },
    /// Closes a tab, keeping it to reopen (revision 19).
    CloseRailTab {
        id: String,
    },
    /// Opens a closed tab again (revision 19).
    ReopenRailTab {
        id: String,
    },
    /// Turns the tabs on (the **+** button) or off (revision 19).
    SetRailTabs {
        on: bool,
    },
    /// Starts an agent that failed or exited again, continuing its session.
    /// Send it only to a chat whose [`Status`](crate::Status) says it
    /// `restarts` (revision 14).
    Restart,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ServerMessage {
    /// The first message on a connection.
    Welcome {
        agent: String,
        /// The Herdr pane the program runs in, when it runs in one.
        #[serde(default)]
        pane: Option<String>,
        version: u32,
    },
    /// The whole transcript as of `cursor`; replaces whatever the client had.
    Snapshot {
        cursor: Cursor,
        transcript: Box<Transcript>,
    },
    /// Entries created or modified since `base_seq` plus current transcript
    /// metadata, bringing a revision 16+ client up to `cursor` in one frame.
    DeltaSnapshot(Box<crate::DeltaSnapshot>),
    /// One change, which brings the client to `cursor`.
    Change { change: Change, cursor: Cursor },
    /// Older entries loaded from the chat's kept thread, sent only to the
    /// client that requested them (revision 8).
    History {
        /// The command that requested this page.
        id: CommandId,
        /// Entries strictly older than the requested boundary, oldest first.
        entries: Vec<crate::Entry>,
        /// Whether entries older than those returned remain on disk.
        has_more: bool,
        /// Whether entries before what remains on disk were trimmed from the
        /// thread file itself.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        trimmed: bool,
    },
    /// A tab's source answering [`Command::LoadRailTab`], sent only to the
    /// client that asked (revision 19).
    RailTabSource {
        /// The command that asked.
        id: CommandId,
        /// The tab.
        tab: String,
        /// The SHA-256 of `source`, as the transcript names it.
        hash: String,
        /// The Luau, or `None` when the program no longer has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Full image payload answering [`Command::LoadMedia`], sent only to the
    /// client that requested it (`Hello::lazy_media`).
    Media {
        /// The command that requested this image.
        id: CommandId,
        /// The requested content-addressed SHA-256 media id.
        media_id: String,
        /// The image bytes, or `None` when the program no longer holds them.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<crate::Image>,
    },
    /// The prompts before the entries the client holds, sent only to the
    /// client that requested them (revision 13).
    Outline {
        /// The command that requested it.
        id: CommandId,
        /// Oldest first.
        turns: Vec<crate::OutlineTurn>,
        /// What is missing between the first two.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<crate::OutlineGap>,
    },
    /// The outcome of one command.
    Ack {
        id: CommandId,
        #[serde(default)]
        rejected: Option<Rejection>,
    },
    /// The program closes the connection after this message.
    Bye { reason: ByeReason },
}

/// Check this in the session task, immediately before accepting the prompt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DeliveryTarget {
    pub epoch: Uuid,
    pub agent: String,
    pub model: Option<String>,
    pub auto_accept: bool,
    /// Automatic resumption also requires an unchanged transcript.
    pub seq: Option<u64>,
}

impl DeliveryTarget {
    pub fn matches(&self, chat: &Transcript, cursor: Cursor) -> bool {
        chat.prompt_delivery_v1
            && !chat.read_only
            && chat.auth.is_none()
            && chat.permissions.is_empty()
            && self.epoch == cursor.epoch
            && self.seq.is_none_or(|seq| {
                seq == cursor.seq
                    && matches!(chat.status, crate::Status::Idle)
                    && !chat.auto_accept
                    && chat.queued.is_empty()
            })
            && self.agent == chat.agent
            && self.auto_accept == chat.auto_accept
            && self.model.as_deref() == chat.current_choice(crate::OptionCategory::Model)
            && chat.status.accepts_prompts()
    }
}

/// Why a command did nothing.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    #[error("the prompt is empty")]
    EmptyPrompt,
    #[error("the prompt is longer than the program accepts")]
    PromptTooLong,
    #[error("the chat is busy, so the watch update was not submitted")]
    WatchBusy,
    #[error("the agent cannot take prompts")]
    NotReady,
    #[error("no turn is running")]
    NotWorking,
    #[error("that permission request was already answered")]
    UnknownPermission,
    #[error("that is not one of the request's options")]
    UnknownOption,
    #[error("the answer is empty, too long, or has more choices than the question takes")]
    InvalidAnswer,
    #[error("the agent has no such mode")]
    UnknownMode,
    #[error("the agent has no such setting, or it does not take that value")]
    UnknownSetting,
    #[error("that prompt is no longer queued")]
    UnknownQueued,
    #[error("the program could not deliver the command to the agent")]
    AgentUnavailable,
    #[error("a prompt takes at most {MAX_ATTACHMENTS} files")]
    TooManyAttachments,
    #[error("too many prompts are waiting; wait for the turn to end")]
    QueueFull,
    #[error("an attached file does not exist or cannot be read")]
    UnknownFile,
    #[error("that work has already ended or cannot be stopped")]
    UnknownActivity,
    /// The chat cannot switch agents now: its agent is in a turn, or, from
    /// a program before agents could change mid-conversation, a prompt
    /// already reached it.
    #[error("the chat's agent cannot change while it is working")]
    AgentFixed,
    #[error("that agent is not installed where the chat runs")]
    AgentMissing,
    #[error(
        "that is not a GitHub pull request address, such as https://github.com/OWNER/REPO/pull/7"
    )]
    InvalidPullRequest,
    #[error("the chat already lists {} pull requests", crate::MAX_PULL_REQUESTS)]
    TooManyPullRequests,
    #[error("the rail panel is malformed or exceeds size and component limits")]
    InvalidRailPanel,
    #[error("the chat already keeps {} rail panels", crate::MAX_RAIL_PANELS)]
    TooManyRailPanels,
    /// The person declined the guest's prompt.
    #[error("the person declined the guest's prompt")]
    Denied,
    /// A connection that relays guest prompts sends nothing else.
    #[error("a connection that relays guest prompts can send only guest prompts")]
    GuestOnly,
    #[error("the guest's name or tool is empty, too long, or holds control characters or quotes")]
    InvalidGuest,
    /// A guest's prompt holds characters that do not show as themselves.
    #[error("the guest's prompt holds control, invisible, or direction-changing characters")]
    HiddenText,
    /// A command this program's version does not know, from a newer client.
    #[error("this chat program is older than Sheprd; start a new chat to use that")]
    Unsupported,
    #[serde(other)]
    #[error("the program refused the command")]
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum ByeReason {
    /// The client speaks another protocol version.
    Version { supported: u32 },
    /// The program is exiting.
    Exiting,
    /// The first message was not `Hello`.
    Handshake,
}

fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}
