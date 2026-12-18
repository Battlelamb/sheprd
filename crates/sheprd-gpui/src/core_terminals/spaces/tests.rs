use super::*;
use crate::browser::Location;
use crate::core_terminals::panes::Panes;
use serde_json::Value;

mod adoption;
mod diff;
mod merge;
mod migration;
mod refused;
mod two_computers;

/// A core's document as herdr-core keeps it: a value and its version, each
/// job applied to the document as it is when the job arrives, as
/// `sheprd_core_client::spaces` does after a conflict.
#[derive(Default)]
struct FakeCore {
    value: Value,
    version: u64,
    writes: u64,
}

impl FakeCore {
    fn spaces(&self) -> Spaces {
        Spaces::from_value(self.value.clone()).unwrap()
    }

    fn run(&mut self, job: Job) -> Outcome {
        let read = self.spaces();
        let (mut spaces, mut adopted, mut reset) = (read.clone(), None, false);
        match job {
            Job::Read => {}
            Job::Update(edits) => {
                for edit in edits {
                    spaces.apply(edit)?;
                }
            }
            Job::Migrate(offer) => {
                let (offer, wiped) = offer.at(self.version);
                reset = wiped;
                if read.writable() {
                    adopted = Some(migrate(&mut spaces, &offer)?);
                }
            }
        }
        if spaces != read {
            self.value = spaces.to_value()?;
            self.version += 1;
            self.writes += 1;
        }
        Ok(Answer {
            adopted,
            reset,
            spaces: self.spaces(),
            version: self.version,
        })
    }
}

/// One computer showing the host: its store and its sync of the core.
struct Client {
    now: Instant,
    store: Store,
    sync: CoreSync,
}

impl Client {
    fn new() -> Self {
        Self {
            now: Instant::now(),
            store: Store::default(),
            sync: CoreSync::new(scope()),
        }
    }

    /// The app restarting: the same saved tabs, a new sync.
    fn restart(&mut self) {
        self.sync = CoreSync::new(scope());
    }

    /// Takes the next job, past every wait, without running it.
    fn send(&mut self) -> Option<Job> {
        self.now += Duration::from_secs(3);
        self.store.name_shared_tabs(&scope(), || new_id(TAB_PREFIX));
        self.sync.next(&self.store, self.now)
    }

    fn finish(&mut self, outcome: Outcome) -> bool {
        if self.sync.finish_quiet(&outcome) {
            return false;
        }
        self.sync.finish(&mut self.store, outcome, self.now)
    }

    /// Sends and finishes jobs against `core` until there is none to send.
    fn settle(&mut self, core: &mut FakeCore) {
        for _ in 0..4 {
            let Some(job) = self.send() else {
                return;
            };
            let outcome = core.run(job);
            self.finish(outcome);
        }
    }

    fn keep(&mut self, label: &str, cwd: &str) -> String {
        self.store
            .keep_workspace(&scope(), label, cwd, false)
            .unwrap()
    }

    fn open(&mut self, workspace: &str, terminal: &str) -> TabId {
        let location = Location::core_terminal(Panes::single(id(terminal)), false);
        self.store
            .open(scope(), workspace, Some(location), None)
            .unwrap()
    }

    fn labels(&self) -> Vec<String> {
        self.store
            .kept_workspaces(&scope())
            .map(|workspace| workspace.label.clone())
            .collect()
    }

    /// Each shared tab's terminals, by workspace label.
    fn tabs(&self) -> Vec<(String, Vec<String>)> {
        let mut tabs: Vec<_> = self
            .store
            .in_scope(&scope())
            .filter_map(|tab| {
                let Some(Location::CoreTerminal { panes, .. }) = &tab.location else {
                    return None;
                };
                let label = self
                    .store
                    .kept_workspace(&scope(), &tab.workspace_id)?
                    .label
                    .clone();
                let terminals = panes
                    .terminals()
                    .iter()
                    .map(|t| t.as_str().to_owned())
                    .collect();
                Some((label, terminals))
            })
            .collect();
        tabs.sort();
        tabs
    }
}

use crate::browser::TabId;

fn scope() -> Scope {
    Scope::endpoint("ssh:box")
}

fn id(terminal: &str) -> TerminalId {
    TerminalId::new(terminal).unwrap()
}

fn tab(label: &str, terminals: &[&str]) -> (String, Vec<String>) {
    (
        label.to_owned(),
        terminals.iter().map(|t| (*t).to_owned()).collect(),
    )
}

#[test]
fn core_sync_leaves_a_tmux_tab_on_its_desktop() {
    let mut client = Client::new();
    let workspace = client.keep("mixed", "/tmp");
    let tmux = TerminalId::new("tmux-01234567-89ab-cdef-0123-456789abcdef").unwrap();
    let local = client.open(&workspace, tmux.as_str());
    client.open(&workspace, "t1");
    client.settle(&mut FakeCore::default());
    assert!(client.store.get(local).unwrap().space.is_none());
    let shared = client.store.shared_view(&scope());
    assert_eq!(shared.tabs.len(), 1);
    assert!(shared.tabs[0].panes.contains(&id("t1")));
}

#[test]
fn mixed_core_and_sheprd_sync_routes_each_worktree_to_its_owning_daemon() {
    let mut store = Store::default();
    let core_ws = store
        .keep_workspace(&scope(), "core-wt", "/tmp/core", false)
        .unwrap();
    let sheprd_ws = store
        .keep_workspace(&scope(), "sheprd-wt", "/tmp/sheprd", false)
        .unwrap();
    let pending_ws = store
        .keep_workspace(&scope(), "pending-wt", "/tmp/pending", false)
        .unwrap();

    let _ = store.open(
        scope(),
        &core_ws,
        Some(Location::core_terminal(Panes::single(id("t1")), false)),
        None,
    );
    let _ = store.open(
        scope(),
        &sheprd_ws,
        Some(Location::core_terminal(
            Panes::single(id("sheprd-1")),
            false,
        )),
        None,
    );
    let mut next_tab = 0usize;
    store.name_shared_tabs(&scope(), || {
        next_tab += 1;
        format!("{TAB_PREFIX}{next_tab}")
    });

    let pending_sheprd: HashSet<String> = [pending_ws.clone()].into_iter().collect();
    let mut core_sync = CoreSync::new_for(scope(), SpacesKind::Core);
    let mut sheprd_sync = CoreSync::new_for(scope(), SpacesKind::Sheprd);
    let mut core_doc = FakeCore::default();
    let mut sheprd_doc = FakeCore::default();
    let mut now = Instant::now();

    // Core is primary (default), Sheprd is secondary (created from Create Worktree picker).
    for _ in 0..4 {
        now += READ_EVERY;
        if let Some(job) = core_sync.next_for(&store, now, true, &pending_sheprd) {
            let outcome = core_doc.run(job);
            core_sync.finish_for(&mut store, outcome, now, true, &pending_sheprd);
        }
        if let Some(job) = sheprd_sync.next_for(&store, now, false, &pending_sheprd) {
            let outcome = sheprd_doc.run(job);
            sheprd_sync.finish_for(&mut store, outcome, now, false, &pending_sheprd);
        }
    }

    // Core document owns ONLY core_ws + t1 (never sheprd_ws, sheprd-1, or pending_ws).
    let core_spaces = core_doc.spaces();
    assert_eq!(core_spaces.workspaces().len(), 1);
    assert_eq!(core_spaces.workspaces()[0].id, core_ws);
    assert_eq!(core_spaces.tabs().len(), 1);
    assert!(core_spaces.tabs()[0].panes.contains(&id("t1")));

    // Sheprd document owns sheprd_ws + sheprd-1 AND pending_ws (never core_ws or t1).
    let sheprd_spaces = sheprd_doc.spaces();
    let sheprd_ws_ids: HashSet<&str> = sheprd_spaces
        .workspaces()
        .iter()
        .map(|w| w.id.as_str())
        .collect();
    assert!(sheprd_ws_ids.contains(sheprd_ws.as_str()));
    assert!(sheprd_ws_ids.contains(pending_ws.as_str()));
    assert!(!sheprd_ws_ids.contains(core_ws.as_str()));
    assert_eq!(sheprd_spaces.tabs().len(), 1);
    assert!(sheprd_spaces.tabs()[0].panes.contains(&id("sheprd-1")));

    // Both daemons' workspaces and tabs survive intact in the shared desktop Store.
    assert!(store.kept_workspace(&scope(), &core_ws).is_some());
    assert!(store.kept_workspace(&scope(), &sheprd_ws).is_some());
    assert!(store.kept_workspace(&scope(), &pending_ws).is_some());
    let all = store.shared_view(&scope());
    assert_eq!(all.tabs.len(), 2);
}

#[test]
fn first_sheprd_tab_can_start_while_its_workspace_is_being_adopted() {
    let mut desk = Client::new();
    let mut daemon = FakeCore::default();
    let mut sync = CoreSync::new_for(scope(), SpacesKind::Sheprd);
    let workspace = desk.keep("checkout", "/src/checkout");
    let pending = HashSet::from([workspace.clone()]);
    let offer = sync
        .next_for(&desk.store, desk.now, false, &pending)
        .unwrap();
    let answer = daemon.run(offer);
    assert!(daemon.spaces().workspace(&workspace).is_some());

    // The launch finishes before the first sync reply. The app assigns a
    // document ID to the tab only when it sends the next job.
    let tab = desk.open(&workspace, "sheprd-first");
    let idle = HashSet::new();
    sync.finish_for(&mut desk.store, answer, desk.now, false, &idle);
    assert!(desk.store.kept_workspace(&scope(), &workspace).is_some());
    assert!(desk.store.get(tab).unwrap().space.is_none());

    desk.store.name_shared_tabs(&scope(), || new_id(TAB_PREFIX));
    desk.now += LOOK_EVERY;
    let job = sync.next_for(&desk.store, desk.now, false, &idle).unwrap();
    let answer = daemon.run(job);
    sync.finish_for(&mut desk.store, answer, desk.now, false, &idle);
    let spaces = daemon.spaces();
    let shared = spaces.tab_holding(&id("sheprd-first")).unwrap();
    assert_eq!(shared.workspace_id, workspace);
    assert_eq!(
        desk.store.get(tab).unwrap().space.as_ref(),
        Some(&shared.id)
    );

    desk.store.forget_kept(&scope(), &workspace);
    desk.now += READ_EVERY;
    let job = sync.next_for(&desk.store, desk.now, false, &idle).unwrap();
    let answer = daemon.run(job);
    sync.finish_for(&mut desk.store, answer, desk.now, false, &idle);
    assert!(daemon.spaces().workspace(&workspace).is_none());
    assert!(desk.store.kept_workspace(&scope(), &workspace).is_none());
}
