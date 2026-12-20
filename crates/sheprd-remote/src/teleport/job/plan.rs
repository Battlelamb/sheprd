//! The review phase: read the source workspace and the destination, and
//! decide what each pane becomes.
use super::{Candidate, Destination, Keeping, Source};
use crate::teleport::{
    core, credentials,
    error::{Error, Result, Step},
    git,
    host::Host,
    launch::{AgentKind, Work, handoff_path},
    layout::{Node, tree},
    provision::Arrival,
    remote::MatchReason,
    snapshot::{HostSnapshot, ProcessInfo, ProcessInfoResult, SnapshotResult},
    terminals::{self, tab_backend},
};
use sheprd_backend::TerminalBackend;
use sheprd_client::shell_quote;
use sheprd_session::{Keeper, panes::MAX_PANES};
use std::{collections::HashMap, sync::atomic::AtomicBool};

/// What the destination pane will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// An idle shell.
    Shell,
    /// Move the agent's session and resume it.
    Resume(AgentKind),
    /// Ask the source agent for a note, then start `to` with it.
    Handoff { note: String, to: AgentKind },
    /// Start the same program afresh.
    Start(Vec<String>),
    /// Run the same command again.
    Run(Vec<String>),
    /// Nothing on the destination can take this over.
    Missing(String),
}

#[derive(Debug, Clone)]
pub struct PanePlan {
    /// Exact source-host process/terminal evidence, retained through confirm.
    pub binding: Option<sheprd_client::herdr::sessions::Binding>,
    pub pane_id: String,
    /// The directory the source program runs in.
    pub cwd: Option<String>,
    pub work: Work,
    pub action: Action,
}

#[derive(Debug, Clone)]
pub struct TabPlan {
    /// Which backend runs the source tab's terminals, and so how its agents
    /// are asked for notes and its programs stopped.
    pub generation: TerminalBackend,
    /// Which backend runs it on the destination; see `destination_backend`.
    pub into: TerminalBackend,
    pub label: Option<String>,
    pub tree: Node,
    pub panes: Vec<PanePlan>,
}

impl TabPlan {
    pub(super) fn pane(&self, id: &str) -> Option<&PanePlan> {
        self.panes.iter().find(|pane| pane.pane_id == id)
    }
}

#[derive(Debug, Clone)]
pub struct Review {
    pub checkout: String,
    pub branch: String,
    pub state: git::SourceState,
    pub tabs: Vec<TabPlan>,
    /// Why an open repository was chosen; `None` when it arrives fresh.
    pub reason: Option<MatchReason>,
    pub github: GitHubAccess,
    pub ignored: crate::teleport::ignored::Files,
}

/// Whether the destination can pull and push to GitHub by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitHubAccess {
    /// It reaches `origin` already, or `origin` is not on GitHub.
    Direct,
    /// It cannot: this machine's `gh` token is installed for the repository.
    Token,
    /// It cannot, and `gh` here is not signed in to lend a token.
    Unavailable,
}

impl Review {
    pub fn panes(&self) -> impl Iterator<Item = &PanePlan> {
        self.tabs.iter().flat_map(|tab| tab.panes.iter())
    }
}

pub(in crate::teleport) fn process_infos(
    host: &Host,
    panes: &[String],
    cancelled: &AtomicBool,
) -> Result<HashMap<String, ProcessInfo>> {
    let body = panes
        .iter()
        .map(|pane| {
            format!(
                "printf '\\036%s\\n' {pane}\nherdr_cli pane process-info --pane {pane} 2>/dev/null || :\n",
                pane = shell_quote(pane)
            )
        })
        .collect::<String>();
    let output = host.query(Step::Review, &body, &[], cancelled)?;
    let output = String::from_utf8_lossy(&output);
    Ok(output
        .split('\u{1e}')
        .filter_map(|section| {
            let (pane, json) = section.split_once('\n')?;
            let info =
                serde_json::from_str::<crate::teleport::snapshot::Envelope<ProcessInfoResult>>(
                    json,
                )
                .ok()?
                .result
                .process_info;
            Some((pane.to_owned(), info))
        })
        .collect())
}

/// Choose what each pane becomes on a destination with `installed` programs.
pub(in crate::teleport) fn plan_action(
    work: &Work,
    installed: &[String],
    note: impl FnOnce() -> String,
) -> Action {
    let has = |program: &str| installed.iter().any(|p| p == program);
    let fallback = || {
        AgentKind::FALLBACKS
            .into_iter()
            .find(|kind| has(kind.binary()))
    };
    match work {
        Work::Shell => Action::Shell,
        Work::Session { agent, .. } if has(agent.binary()) => Action::Resume(*agent),
        Work::Session { agent, .. } => fallback().map_or_else(
            || Action::Missing(agent.binary().to_owned()),
            |to| Action::Handoff { note: note(), to },
        ),
        Work::Agent { name, argv } => match AgentKind::parse(name) {
            Some(kind) if kind.takes_prompt() && has(kind.binary()) => Action::Handoff {
                note: note(),
                to: kind,
            },
            _ if work.program().is_some_and(has) => Action::Start(argv.clone()),
            _ => fallback().map_or_else(
                || Action::Missing(name.clone()),
                |to| Action::Handoff { note: note(), to },
            ),
        },
        Work::Command(argv) => Action::Run(argv.clone()),
    }
}

/// Read the source workspace and the destination, and decide what moves.
pub fn review(source: &Source, destination: &Candidate, cancelled: &AtomicBool) -> Result<Review> {
    let host = &source.place.host;
    // A workspace the app keeps has no Herdr 1 tabs, and Herdr 1 may not
    // even be installed; its folder, perhaps a subfolder, names the checkout.
    let (snapshot, checkout) = match &source.keeping {
        Keeping::App { checkout } => (
            HostSnapshot::default(),
            git::toplevel(host, checkout, Step::Review, cancelled)?,
        ),
        Keeping::Herdr1 => {
            let snapshot: SnapshotResult =
                host.herdr(Step::Review, &["api", "snapshot"], cancelled)?;
            let snapshot = snapshot.snapshot;
            let checkout = snapshot
                .workspace(&source.workspace_id)
                .and_then(|workspace| workspace.worktree.as_ref())
                .filter(|worktree| worktree.is_linked_worktree)
                .map(|worktree| worktree.checkout_path.clone())
                .ok_or(Error::WorkspaceGone)?;
            (snapshot, checkout)
        }
    };
    let state = git::source_state(host, &checkout, cancelled)?;
    let branch = state.branch.clone().ok_or(Error::DetachedHead)?;
    // A fresh clone has no branch to collide with; anything already there does.
    let key = match &destination.destination {
        Destination::Open { repository, .. } => Some(repository.key.as_str()),
        Destination::Arrive(Arrival::Existing { key, .. }) => Some(key.as_str()),
        Destination::Arrive(Arrival::Clone { .. }) => None,
        // The checkout there is this branch's, and is backed up before reuse.
        Destination::Reclaim { .. } => None,
    };
    if let Some(key) = key {
        let dest = git::destination_branch(&destination.place.host, key, &branch, cancelled)?;
        git::check_destination(host, &checkout, &branch, &dest, cancelled)?;
    }

    let tabs = snapshot.tabs_of(&source.workspace_id);
    let pane_ids: Vec<String> = snapshot
        .panes
        .iter()
        .filter(|pane| tabs.iter().any(|tab| tab.tab_id == pane.tab_id))
        .map(|pane| pane.pane_id.clone())
        .collect();
    let processes = process_infos(host, &pane_ids, cancelled)?;
    let mut works: Vec<(String, Work, Option<String>)> = pane_ids
        .iter()
        .filter_map(|id| {
            let pane = snapshot.pane(id)?;
            let process = processes.get(id).cloned().unwrap_or_default();
            let cwd = process
                .foreground_job()
                .and_then(|job| job.cwd.clone())
                .or_else(|| pane.foreground_cwd.clone())
                .or_else(|| pane.cwd.clone());
            Some((id.clone(), Work::classify(pane, &process), cwd))
        })
        .collect();
    // The app's Herdr 2 and tmux tabs in the workspace, read from the
    // backend that runs each.
    let app_ids = core::ids(&source.core_tabs);
    // Explicitly absent evidence permits handoff. Malformed or stale evidence,
    // transport failures and unmapped configuration must not masquerade as it.
    let (app_terminals, sessions) = terminals::read(host, &app_ids, cancelled)?;
    for id in app_ids {
        let terminal = app_terminals.get(&id).cloned().unwrap_or_default();
        let work = core::work(&terminal, sessions.sessions.get(&id));
        let cwd = terminal.cwd();
        works.push((id, work, cwd));
    }
    let mut programs: Vec<&str> = AgentKind::FALLBACKS.iter().map(|k| k.binary()).collect();
    programs.extend(works.iter().filter_map(|(_, work, _)| work.program()));
    programs.sort_unstable();
    programs.dedup();
    let installed = destination
        .place
        .host
        .installed(Step::Review, &programs, cancelled)?;

    let github = match destination
        .origin
        .as_deref()
        .filter(|origin| credentials::is_github(origin))
    {
        Some(origin) if !credentials::reachable(&destination.place.host, origin, cancelled)? => {
            if credentials::local_token(cancelled)?.is_some() {
                GitHubAccess::Token
            } else {
                GitHubAccess::Unavailable
            }
        }
        _ => GitHubAccess::Direct,
    };

    // Where the app keeps the workspaces, every tab moves into a backend
    // the app runs: Herdr 1 has no workspace there.
    let kept = destination.lands_in == Keeper::App;
    let sources: Vec<TerminalBackend> = std::iter::repeat_n(TerminalBackend::Herdr, tabs.len())
        .chain(source.core_tabs.iter().map(tab_backend))
        .collect();
    let there = Backends::probe(
        &destination.place.host,
        &wanted(&sources, source.terminals, kept),
        cancelled,
    )?;
    let into = |backend| {
        destination_backend(backend, source.terminals, kept, |b| there.has(b)).ok_or_else(|| {
            let host = destination.place.label.clone();
            match source.terminals {
                TerminalBackend::Tmux => Error::TmuxMissing { host },
                _ => Error::CoreMissing { host },
            }
        })
    };
    let mut notes = 0;
    let host = destination.place.label.as_str();
    let mut planned: Vec<TabPlan> = tabs
        .iter()
        .map(|tab| {
            let node = tab_tree(&snapshot, tab);
            let label = source.tab_labels.get(&tab.tab_id).cloned();
            let target = TabTarget {
                from: TerminalBackend::Herdr,
                into: into(TerminalBackend::Herdr)?,
                kept,
                host,
            };
            plan_tree(target, label, node, &works, &installed, &mut notes)
        })
        .collect::<Result<_>>()?;
    for panes in &source.core_tabs {
        let from = tab_backend(panes);
        let target = TabTarget {
            from,
            into: into(from)?,
            kept,
            host,
        };
        let tree = core::tree(panes);
        planned.push(plan_tree(
            target, None, tree, &works, &installed, &mut notes,
        )?);
    }
    for tab in &mut planned {
        if tab.generation != TerminalBackend::Herdr {
            for pane in &mut tab.panes {
                if app_terminals
                    .get(&pane.pane_id)
                    .and_then(|terminal| terminal.foreground.as_ref())
                    .is_some_and(|front| front.joined)
                {
                    refuse_joined(&pane.action, &source.place.label)?;
                }
                pane.binding = sessions.bindings.get(&pane.pane_id).cloned();
            }
        }
    }
    Ok(Review {
        checkout,
        branch,
        state,
        tabs: planned,
        ignored: Default::default(),
        reason: match &destination.destination {
            Destination::Open { reason, .. } => Some(*reason),
            Destination::Arrive(_) | Destination::Reclaim { .. } => None,
        },
        github,
    })
}

/// Where a tab run by `backend` here runs on the destination: in its own
/// backend when that is Herdr 2 or tmux and the destination has it, else in
/// the one new terminals use (`preferred`) when that is Herdr 2 or tmux and
/// there, else in Herdr 1. A workspace the app keeps holds no Herdr 1 tab, so
/// there any backend the app runs will do. `None` when none is there.
fn destination_backend(
    backend: TerminalBackend,
    preferred: TerminalBackend,
    kept: bool,
    has: impl Fn(TerminalBackend) -> bool,
) -> Option<TerminalBackend> {
    candidates(backend, preferred, kept).find(|candidate| has(*candidate))
}

fn candidates(
    backend: TerminalBackend,
    preferred: TerminalBackend,
    kept: bool,
) -> impl Iterator<Item = TerminalBackend> {
    let app = |b: TerminalBackend| (b != TerminalBackend::Herdr).then_some(b);
    let rest: &[TerminalBackend] = if kept {
        &[TerminalBackend::Core, TerminalBackend::Tmux]
    } else {
        &[TerminalBackend::Herdr]
    };
    app(backend)
        .into_iter()
        .chain(app(preferred))
        .chain(rest.iter().copied())
}

/// The backends a review may place tabs in, so only those are probed.
fn wanted(
    sources: &[TerminalBackend],
    preferred: TerminalBackend,
    kept: bool,
) -> Vec<TerminalBackend> {
    let mut wanted: Vec<TerminalBackend> = Vec::new();
    for source in sources {
        for candidate in candidates(*source, preferred, kept) {
            if !wanted.contains(&candidate) {
                wanted.push(candidate);
            }
        }
    }
    wanted
}

/// Which backends a destination runs, probed once per review.
struct Backends(Vec<TerminalBackend>);

impl Backends {
    fn probe(host: &Host, wanted: &[TerminalBackend], cancelled: &AtomicBool) -> Result<Self> {
        let mut found = Vec::new();
        for backend in wanted {
            if terminals::available(host, *backend, cancelled)? {
                found.push(*backend);
            }
        }
        Ok(Self(found))
    }

    fn has(&self, backend: TerminalBackend) -> bool {
        self.0.contains(&backend)
    }
}

/// A Herdr 1 tab's split tree, or its panes in a row when its layout
/// cannot be read.
fn tab_tree(snapshot: &HostSnapshot, tab: &crate::teleport::snapshot::Tab) -> Node {
    let members: Vec<String> = snapshot
        .panes
        .iter()
        .filter(|pane| pane.tab_id == tab.tab_id)
        .map(|pane| pane.pane_id.clone())
        .collect();
    snapshot
        .layout(&tab.tab_id)
        .and_then(tree)
        .or_else(|| Node::row(&members))
        .unwrap_or_else(|| Node::Pane(String::new()))
}

/// Source and destination placement for one tab during planning.
#[derive(Clone, Copy)]
struct TabTarget<'a> {
    from: TerminalBackend,
    into: TerminalBackend,
    kept: bool,
    host: &'a str,
}

/// What each pane of one source tab, laid out as `node`, becomes, as it
/// moves from one backend `into` one on the destination. A tab with more
/// panes than an app tab holds stays in Herdr 1, unless it lands in a
/// workspace the app `kept`, which holds only app tabs: there the move is
/// refused before anything changes.
fn plan_tree(
    target: TabTarget<'_>,
    label: Option<String>,
    node: Node,
    works: &[(String, Work, Option<String>)],
    installed: &[String],
    notes: &mut usize,
) -> Result<TabPlan> {
    let slots = node.plan().slots;
    if target.kept && slots.len() > MAX_PANES {
        return Err(Error::TabTooLarge {
            panes: slots.len(),
            most: MAX_PANES,
        });
    }
    let into = if slots.len() > MAX_PANES {
        TerminalBackend::Herdr
    } else {
        target.into
    };
    let mut panes = Vec::new();
    for id in slots {
        let Some((_, work, cwd)) = works.iter().find(|(pane, ..)| *pane == id) else {
            continue;
        };
        let mut note = || {
            let path = handoff_path(*notes);
            *notes += 1;
            path
        };
        let action = match plan_action(work, installed, &mut note) {
            // A resume that could never be confirmed there would only fail
            // the move once the agent started: hand off to an agent that
            // takes a prompt instead, or refuse when none is installed.
            Action::Resume(agent) if !confirms_resume(into, agent) => {
                let to = agent.takes_prompt().then_some(agent).or_else(|| {
                    AgentKind::FALLBACKS
                        .into_iter()
                        .find(|kind| installed.iter().any(|p| p == kind.binary()))
                });
                let to = to.ok_or_else(|| Error::TmuxHandoffUnavailable {
                    agent: agent.name(),
                    host: target.host.to_owned(),
                })?;
                Action::Handoff { note: note(), to }
            }
            action => action,
        };
        panes.push(PanePlan {
            binding: None,
            pane_id: id,
            cwd: cwd.clone(),
            work: work.clone(),
            action,
        });
    }
    Ok(TabPlan {
        generation: target.from,
        into,
        label,
        tree: node,
        panes,
    })
}

/// Refuses a planned action that would run a program again from arguments
/// read joined, which may not be the ones it was started with. A shell, or
/// an agent that resumes or takes a handoff note, starts afresh without them.
fn refuse_joined(action: &Action, host: &str) -> Result<()> {
    let argv = match action {
        Action::Run(argv) | Action::Start(argv) => argv,
        Action::Shell | Action::Resume(_) | Action::Handoff { .. } | Action::Missing(_) => {
            return Ok(());
        }
    };
    Err(Error::ArgumentsJoined {
        program: argv.first().cloned().unwrap_or_default(),
        host: host.to_owned(),
    })
}

/// Whether a destination terminal in `backend` can show that `agent` resumed
/// the session it was given. tmux reports no agent's session; only Claude
/// Code records its own, which Teleport reads.
fn confirms_resume(backend: TerminalBackend, agent: AgentKind) -> bool {
    backend != TerminalBackend::Tmux || agent == AgentKind::Claude
}

#[cfg(test)]
mod tests;
