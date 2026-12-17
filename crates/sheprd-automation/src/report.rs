//! What `herdr-automate ... --json` prints: the contract between the
//! daemon's command line and its clients, Sheprd first. Plain types with
//! no engine behind them, so a client can read them without building Luau.
//! Times are Unix seconds.

use serde::{Deserialize, Serialize};

/// Bumped when a client could misread a report.
pub const PROTOCOL: u32 = 1;

/// Bounded stdin plan returned by `check-draft NAME --json`. The host
/// compares the hash with its exact bytes before showing or saving a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftPlan {
    pub hash: String,
    pub text: String,
    pub uses_run: bool,
}

#[cfg(feature = "engine")]
impl DraftPlan {
    pub fn build(source: &crate::Source) -> crate::Result<Self> {
        let plan = crate::Plan::build(source, crate::Limits::default())?;
        Ok(Self {
            hash: plan.hash.clone(),
            text: plan.to_string(),
            uses_run: plan.uses_run(),
        })
    }
}

/// The longest log text one answer carries.
pub const MAX_LOG_BYTES: usize = 256 * 1024;

/// `herdr-automate status --json`: everything a client shows for a host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub protocol: u32,
    pub version: String,
    pub daemon: Daemon,
    pub caps: HostCaps,
    /// Tokens every automated agent used today, in the host's zone.
    pub today: Tokens,
    /// Registered repository paths on this host.
    #[serde(default)]
    pub repos: Vec<String>,
    pub scripts: Vec<ScriptStatus>,
    /// Recent runs of every script, newest first, at most [`RECENT_RUNS`].
    pub runs: Vec<RunSummary>,
}

pub const RECENT_RUNS: usize = 50;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Daemon {
    /// A daemon holds the lock and beat within the last minute.
    pub running: bool,
    pub pid: Option<u32>,
    pub version: Option<String>,
    pub started_at: Option<i64>,
    pub beat_at: Option<i64>,
    /// Scheduling is paused on this host; running agents go on.
    pub paused_all: bool,
    /// A user service keeps the daemon running across reboots.
    pub service: bool,
}

/// Caps for the whole host, on top of each script's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCaps {
    pub max_agents: u32,
    pub max_tokens_per_day: u64,
}

impl Default for HostCaps {
    fn default() -> Self {
        Self {
            max_agents: 3,
            max_tokens_per_day: 10_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    pub fn total(self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }
}

impl std::ops::Add for Tokens {
    type Output = Self;

    /// Saturates rather than wraps: these are counts from untrusted files.
    fn add(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScriptState {
    /// New or changed since it was approved on this host; it does nothing.
    AwaitingApproval,
    Active,
    Paused,
    Disabled,
    /// It does not load or plan; `reason` says why.
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptStatus {
    /// The file, which identifies the script on its host.
    pub path: String,
    pub name: String,
    /// The repository it belongs to; `None` for a personal script.
    pub repo: Option<String>,
    pub hash: String,
    pub state: ScriptState,
    /// Why it is paused or invalid.
    pub reason: Option<String>,
    pub caps: Option<ScriptCaps>,
    pub triggers: Vec<TriggerStatus>,
    /// The plan as `check` prints it.
    pub plan: Option<String>,
    pub last_run: Option<RunSummary>,
    /// The run going on now, if any.
    pub running: Option<i64>,
    /// `None` when no agent of the script has known token counts today.
    pub tokens_today: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptCaps {
    pub agents_per_run: u32,
    pub tokens_per_day: u64,
    pub wall_time_seconds: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerStatus {
    pub index: usize,
    pub name: Option<String>,
    /// Human-readable display title from `sheprd.action { title = "..." }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// As people read it: `daily at 03:00`, `every 6h`, `manual only`.
    pub schedule: String,
    pub zone: String,
    /// When it fires next; `None` for manual triggers and inactive scripts.
    pub next: Option<i64>,
    /// What its handler accepts (once per item, or as a batch when `batch` is true).
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "accepts")]
    pub for_each: Option<InputKind>,
    /// When true, all resolved items reach one pass through `fire.batch`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub batch: bool,
}

/// What kind of item an action or `for_each` trigger accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InputKind {
    // keep-sorted start
    File,
    Issue,
    Pane,
    Pr,
    Repo,
    Space,
    // keep-sorted end
}

/// Alias kept for callers written before `InputKind` generalized `ForEach`.
pub type ForEach = InputKind;

impl InputKind {
    pub const ALL: &[Self] = &[
        Self::File,
        Self::Issue,
        Self::Pane,
        Self::Pr,
        Self::Repo,
        Self::Space,
    ];

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "file" => Some(Self::File),
            "issue" => Some(Self::Issue),
            "pane" => Some(Self::Pane),
            "pr" => Some(Self::Pr),
            "repo" => Some(Self::Repo),
            "space" => Some(Self::Space),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Issue => "issue",
            Self::Pane => "pane",
            Self::Pr => "pr",
            Self::Repo => "repo",
            Self::Space => "space",
        }
    }
}

/// One typed reference passed to a manual automation run.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum ItemRef {
    Space {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    Pane {
        id: String,
    },
    Pr {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pane: Option<String>,
    },
    Issue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        number: u64,
    },
    Repo {
        path: String,
    },
    File {
        path: String,
    },
}

impl ItemRef {
    pub fn kind(&self) -> InputKind {
        match self {
            Self::Space { .. } => InputKind::Space,
            Self::Pane { .. } => InputKind::Pane,
            Self::Pr { .. } => InputKind::Pr,
            Self::Issue { .. } => InputKind::Issue,
            Self::Repo { .. } => InputKind::Repo,
            Self::File { .. } => InputKind::File,
        }
    }
}

/// What the phone confirmed. The target digest also binds the layout boot
/// and Git checkout. The worker asks the serving host to verify it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmedSpace {
    pub target: String,
    pub workspace: String,
    pub cwd: String,
    pub repo: String,
    pub branch: Option<String>,
    pub script_hash: String,
}

/// What someone started an input-taking run for, limiting it to those items.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunInput {
    pub kind: InputKind,
    pub items: Vec<ItemRef>,
    /// The commit an `on_commit` run reviews, as the daemon saw it settle.
    /// Boxed: most inputs have none, and `RunInput` travels inside commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<Box<CommitRange>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed: Option<Box<ConfirmedSpace>>,
}

/// The commit an `on_commit` run is for, and where its review starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRange {
    /// The commit that settled.
    pub head: String,
    /// The last commit a run of the trigger completed on in that space;
    /// empty for none, when the review starts at `head`'s parent.
    #[serde(default)]
    pub since: String,
}

impl RunInput {
    pub fn new(kind: InputKind, items: Vec<ItemRef>) -> Self {
        Self {
            kind,
            items,
            commit: None,
            confirmed: None,
        }
    }

    /// A single PR selected through the chat pane working on it (legacy `--pane` on a PR trigger).
    pub fn pr_pane(pane: impl Into<String>) -> Self {
        Self::new(
            InputKind::Pr,
            vec![ItemRef::Pr {
                repo: None,
                number: None,
                pane: Some(pane.into()),
            }],
        )
    }

    pub fn confirmed_space(space: ConfirmedSpace) -> Self {
        let item = ItemRef::Space {
            id: Some(space.workspace.clone()),
            path: Some(space.cwd.clone()),
            name: None,
        };
        let mut input = Self::new(InputKind::Space, vec![item]);
        input.confirmed = Some(Box::new(space));
        input
    }

    /// Spaces referenced by Herdr workspace ID.
    pub fn spaces(ids: impl IntoIterator<Item = String>) -> Self {
        Self::new(
            InputKind::Space,
            ids.into_iter()
                .map(|id| ItemRef::Space {
                    id: Some(id),
                    path: None,
                    name: None,
                })
                .collect(),
        )
    }

    /// Panes referenced by pane/terminal ID.
    pub fn panes(ids: impl IntoIterator<Item = String>) -> Self {
        Self::new(
            InputKind::Pane,
            ids.into_iter().map(|id| ItemRef::Pane { id }).collect(),
        )
    }

    /// When this input holds a single pane ID (from `--pane`), returns it so a
    /// `--pane` flag can drive either a `pane` action or a legacy `pr` trigger.
    pub fn single_pane_id(&self) -> Option<&str> {
        match (self.kind, self.items.as_slice()) {
            (InputKind::Pane, [ItemRef::Pane { id }]) => Some(id.as_str()),
            (
                InputKind::Pr,
                [
                    ItemRef::Pr {
                        repo: None,
                        number: None,
                        pane: Some(pane),
                    },
                ],
            ) => Some(pane.as_str()),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for RunInput {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Current {
                kind: InputKind,
                items: Vec<ItemRef>,
                #[serde(default)]
                commit: Option<Box<CommitRange>>,
                confirmed: Option<Box<ConfirmedSpace>>,
            },
            LegacyPane {
                pane: String,
            },
            LegacySpaces {
                spaces: Vec<String>,
            },
        }
        Ok(match Wire::deserialize(deserializer)? {
            Wire::Current {
                kind,
                items,
                commit,
                confirmed,
            } => Self {
                kind,
                items,
                commit,
                confirmed,
            },
            Wire::LegacyPane { pane } => Self::pr_pane(pane),
            Wire::LegacySpaces { spaces } => Self::spaces(spaces),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// Its schedule came round.
    Schedule,
    /// Its schedule came round while the daemon was down.
    Late,
    /// Someone started it.
    Manual,
    /// A space settled on a new commit (`sheprd.on_commit`).
    Commit,
    /// GitHub reported a pull request's new state (`sheprd.on_pr`).
    PullRequest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunState {
    Running,
    Completed,
    /// A checked step failed.
    Stopped,
    /// The daemon stopped it: a cap, a stop request, or a step off its plan.
    Halted,
    /// The script errored or ran past a budget.
    Failed,
    /// The daemon went away while it ran; it is not resumed.
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: i64,
    pub script: String,
    pub name: String,
    pub trigger: usize,
    pub trigger_name: Option<String>,
    pub reason: Reason,
    /// The occurrence a scheduled run stands for.
    pub scheduled: Option<i64>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub state: RunState,
    /// Why it stopped, halted or failed.
    pub detail: Option<String>,
    pub steps: u32,
    /// The step running now, counting from 1.
    pub current_step: Option<u32>,
    pub agents: u32,
    pub tokens: Option<u64>,
    /// What a person started the run for; `None` for every other run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<RunInput>,
}

/// `herdr-automate runs show ID --json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunDetail {
    pub run: RunSummary,
    pub steps: Vec<StepRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepState {
    Running,
    Succeeded,
    Failed,
    Halted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepRecord {
    /// Counting from 1, as the plan numbers steps.
    pub position: u32,
    /// The step's name: `agent`, `pull`, `sh`, ...
    pub kind: String,
    /// The step as the plan reads it, tokens filled in.
    pub summary: String,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    pub state: StepState,
    pub exit: Option<i32>,
    /// The end of its output, at most a few kilobytes.
    pub log_tail: String,
    pub worktree: Option<String>,
    /// The pane an agent runs in: a Herdr pane ID, a herdr-core terminal
    /// address, or a tmux terminal ID, as `terminals` says.
    pub pane: Option<String>,
    /// Which Herdr runs `pane`. Older daemons only drove Herdr 1.
    #[serde(default)]
    pub terminals: Terminals,
    pub usage: Usage,
}

/// Which Herdr runs the terminals of a host's automations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Terminals {
    /// Herdr 1, through the `herdr` command line.
    #[default]
    Herdr,
    /// herdr-core (Herdr 2), through its socket.
    HerdrCore,
    /// Sheprd's tmux server, whose agents run as Sheprd chats.
    Tmux,
    /// Sheprd's native session daemon (`sheprd-acp daemon`).
    Sheprd,
}

impl Terminals {
    /// The name settings and the database use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Herdr => "herdr",
            Self::HerdrCore => "herdr-core",
            Self::Tmux => "tmux",
            Self::Sheprd => "sheprd",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Herdr, Self::HerdrCore, Self::Tmux, Self::Sheprd]
            .into_iter()
            .find(|terminals| terminals.name() == name)
    }
}

/// What a step or run used. `None` means not measured, never zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub tokens: Option<Tokens>,
    pub cpu_ms: Option<u64>,
    pub peak_memory: Option<u64>,
}

/// `herdr-automate usage --json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    pub since: i64,
    pub by: String,
    /// Largest token use first.
    pub rows: Vec<UsageRow>,
    pub total: Usage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    /// What the row adds up: a script path, a run id, or a step.
    pub key: String,
    pub label: String,
    pub runs: u32,
    pub usage: Usage,
}

/// `herdr-automate log ... --json`: a bounded slice of a log.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogText {
    pub text: String,
    /// The text is the end of a longer log.
    pub truncated: bool,
}

/// The answer to a command that changes something.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Done {
    pub ok: bool,
    pub message: String,
    /// The run a `run-now` queued or started, when known.
    pub run: Option<i64>,
}
