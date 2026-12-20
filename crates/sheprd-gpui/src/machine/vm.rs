//! Live virtual machine lifecycle state on the main thread.
//!
//! A machine belongs to no window or tab: its tab can close or move to
//! another window while it runs. On macOS it does not belong to the app
//! either: the machine service runs it ([`super::backend::apple`]), and this
//! module follows what the service says of it. On Linux the app runs it. This
//! module owns view attachment policy, capacity admission, and capability
//! checks, and on Linux the lifecycle transitions.

#[cfg(target_os = "macos")]
use super::backend::apple::{self, AppleVm as HostVm, View};
#[cfg(target_os = "linux")]
use super::backend::{
    StopReason,
    kvm::{KvmVm as HostVm, RfbSession},
};
use super::{
    Display, Error, Name, Result, agent, configuration::Bundle, metadata::MachineCapabilities,
    quit, store,
};
use gpui::{App, AsyncApp, Task};
#[cfg(target_os = "macos")]
use sheprd_vm::protocol;
#[cfg(target_os = "macos")]
use std::os::fd::OwnedFd;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

/// A machine that exists, its backend handle, and its active capabilities.
#[derive(Clone)]
struct Live {
    vm: HostVm,
    os: super::metadata::GuestOs,
    capabilities: MachineCapabilities,
    /// Guest RAM allocation in GiB, used to enforce host memory headroom.
    #[cfg(target_os = "linux")]
    memory_gib: u16,
    /// Whether the user asked for the display to follow the tab.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fit: bool,
}

impl Live {
    #[cfg(target_os = "macos")]
    fn auto_resize(&self) -> bool {
        self.fit && self.capabilities.dynamic_display
    }
}

enum Phase {
    Stopped,
    /// Files are being read, or the machine is booting or resuming.
    Starting(Option<Live>),
    Running(Live),
    /// Its state is being written; it stops once that is done.
    Saving(Live),
    Failed(String),
}

impl Phase {
    fn live(&self) -> Option<&Live> {
        match self {
            Self::Running(live) | Self::Saving(live) | Self::Starting(Some(live)) => Some(live),
            Self::Stopped | Self::Starting(None) | Self::Failed(_) => None,
        }
    }
}

/// What a machine is doing, for the window to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Stopped,
    Starting,
    Running,
    Saving,
    Failed(String),
}

struct Entry {
    phase: Phase,
    /// Every tab's native view on it (macOS), each shown once it runs.
    #[cfg(target_os = "macos")]
    views: Vec<View>,
    /// The last change the service told of.
    #[cfg(target_os = "macos")]
    revision: u64,
    /// Its files are going, so nothing may start it.
    held: bool,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            phase: Phase::Stopped,
            #[cfg(target_os = "macos")]
            views: Vec::new(),
            #[cfg(target_os = "macos")]
            revision: 0,
            held: false,
        }
    }
}

thread_local! {
    static MACHINES: RefCell<HashMap<Name, Entry>> = RefCell::default();
    /// Set once the app asked the service which machines it has.
    #[cfg(target_os = "macos")]
    static ADOPTING: Cell<bool> = const { Cell::new(false) };
    /// For the backend's callbacks, which arrive with no `App` at hand.
    static APP: OnceCell<AsyncApp> = const { OnceCell::new() };
    /// Set as the app quits, so no machine starts that the quit does not know.
    #[cfg(target_os = "linux")]
    static CLOSED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(target_os = "linux")]
/// Called by the host backend when a live VM stops on its own or fails.
pub(super) fn on_backend_stopped(name: Name, reason: StopReason) {
    let phase = match reason {
        StopReason::GuestStopped => Phase::Stopped,
        StopReason::Failed(message) => Phase::Failed(message),
    };
    if let Some(app) = app() {
        app.update(|cx| set_phase(&name, phase, cx));
    }
}

/// Starts no machine from now on: the app is quitting.
#[cfg(target_os = "linux")]
pub(super) fn close() {
    CLOSED.set(true);
}

#[cfg(target_os = "linux")]
pub(super) fn reopen() {
    CLOSED.set(false);
}

/// Whether machine `name` may start.
fn startable(name: &Name) -> bool {
    #[cfg(target_os = "linux")]
    if CLOSED.get() {
        return false;
    }
    !with(name, |machine| machine.held)
}

pub(super) fn app() -> Option<AsyncApp> {
    APP.with(|app| app.get().cloned())
}

fn with<T>(name: &Name, read: impl FnOnce(&mut Entry) -> T) -> T {
    MACHINES.with(|machines| read(machines.borrow_mut().entry(name.clone()).or_default()))
}

/// What machine `name` is doing.
pub(crate) fn status(name: &Name) -> Status {
    MACHINES.with(
        |machines| match machines.borrow().get(name).map(|m| &m.phase) {
            None | Some(Phase::Stopped) => Status::Stopped,
            Some(Phase::Starting(_)) => Status::Starting,
            Some(Phase::Running(_)) => Status::Running,
            Some(Phase::Saving(_)) => Status::Saving,
            Some(Phase::Failed(message)) => Status::Failed(message.clone()),
        },
    )
}

/// Capabilities reported by a currently live machine, or `None` when stopped.
#[cfg(target_os = "linux")]
pub(super) fn live_capabilities(name: &Name) -> Option<MachineCapabilities> {
    MACHINES.with(|machines| {
        machines
            .borrow()
            .get(name)
            .and_then(|entry| entry.phase.live())
            .map(|live| live.capabilities)
    })
}

/// Guest OS of a currently live machine, or `None` when stopped.
pub(crate) fn guest_os(name: &Name) -> Option<super::metadata::GuestOs> {
    MACHINES.with(|machines| {
        machines
            .borrow()
            .get(name)
            .and_then(|entry| entry.phase.live())
            .map(|live| live.os)
    })
}

/// Opens a raw vsock connection to the guest agent in running machine `name`
/// for persistent binary streaming (`op: "stream"`).
#[cfg(target_os = "macos")]
pub(super) fn connect_agent(name: &Name, port: u32, cx: &mut App) -> Task<agent::Result<OwnedFd>> {
    let vm = MACHINES.with(
        |machines| match machines.borrow().get(name).map(|m| &m.phase) {
            Some(Phase::Running(live)) => Some(live.vm.clone()),
            _ => None,
        },
    );
    match vm {
        Some(vm) => vm.connect_vsock(port, cx),
        None => Task::ready(Err(agent::Error::NotRunning(name.clone()))),
    }
}

/// Exchanges one framed JSON request/reply with the guest agent in running
/// machine `name`, handling transport serialization inside the host backend.
pub(super) fn exchange_agent(
    name: &Name,
    port: u32,
    request: agent::Request,
    read_timeout: std::time::Duration,
    write_timeout: std::time::Duration,
    cx: &mut App,
) -> Task<agent::Result<Vec<u8>>> {
    let vm = MACHINES.with(
        |machines| match machines.borrow().get(name).map(|m| &m.phase) {
            Some(Phase::Running(live)) => Some(live.vm.clone()),
            _ => None,
        },
    );
    match vm {
        #[cfg(target_os = "macos")]
        Some(vm) => {
            let task = vm.connect_vsock(port, cx);
            let background = cx.background_executor().clone();
            cx.spawn(async move |_: &mut AsyncApp| {
                let fd = task.await?;
                background
                    .spawn(async move {
                        let stream = std::os::unix::net::UnixStream::from(fd);
                        stream
                            .set_read_timeout(Some(read_timeout))
                            .map_err(agent::Error::Io)?;
                        stream
                            .set_write_timeout(Some(write_timeout))
                            .map_err(agent::Error::Io)?;
                        sheprd_machine_protocol::exchange(&stream, &request)
                            .map_err(agent::Error::from)
                    })
                    .await
            })
        }
        #[cfg(target_os = "linux")]
        Some(vm) => {
            let _ = port;
            vm.exchange_agent(name, request, read_timeout, write_timeout, cx)
        }
        None => Task::ready(Err(agent::Error::NotRunning(name.clone()))),
    }
}

/// Live local RFB display session for a running Linux KVM VM, if active.
#[cfg(target_os = "linux")]
pub(crate) fn display_session(name: &Name) -> Option<RfbSession> {
    MACHINES.with(|machines| {
        machines
            .borrow()
            .get(name)
            .and_then(|entry| entry.phase.live())
            .and_then(|live| live.vm.display_session())
    })
}

/// True when `name` is a running Custom QEMU VM booted with an empty disk and
/// no attached installer ISO.
#[cfg(target_os = "linux")]
pub(crate) fn custom_unbootable_hint(name: &Name) -> bool {
    MACHINES.with(|machines| {
        machines
            .borrow()
            .get(name)
            .and_then(|entry| entry.phase.live())
            .is_some_and(|live| live.vm.custom_unbootable_hint())
    })
}

/// The machines taking this host's memory and CPU, whether a tab shows them
/// or not, by name.
pub(crate) fn running() -> Vec<Name> {
    let mut names: Vec<Name> = MACHINES.with(|machines| {
        machines
            .borrow()
            .iter()
            .filter(|(_, machine)| {
                matches!(
                    machine.phase,
                    Phase::Starting(_) | Phase::Running(_) | Phase::Saving(_)
                )
            })
            .map(|(name, _)| name.clone())
            .collect()
    });
    names.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    names
}

/// Starting and saving guests still occupy a slot. Called on the app thread.
pub(crate) fn capacity() -> crate::control::protocol::tabs::MachineCapacity {
    let in_use = u32::try_from(running().len())
        .unwrap_or(u32::MAX)
        .saturating_add(u32::from(crate::machine::install::occupies_slot()));
    #[cfg(target_os = "linux")]
    {
        let limit = super::Limits::host_kvm_slot_limit(super::settings::configured_max_active());
        crate::control::protocol::tabs::MachineCapacity::new_with_limit(in_use, limit)
    }
    #[cfg(not(target_os = "linux"))]
    {
        crate::control::protocol::tabs::MachineCapacity::new(in_use)
    }
}

/// Opening an already active guest needs no new slot.
pub(crate) fn check_capacity(name: &Name) -> Result<()> {
    check_capacity_for(status(name), capacity())
}

/// [`check_capacity`] against `capacity`, which also counts other
/// programs' VMs ([`super::lend::Survey`]).
pub(crate) fn check_capacity_in(
    name: &Name,
    capacity: crate::control::protocol::tabs::MachineCapacity,
) -> Result<()> {
    check_capacity_for(status(name), capacity)
}

fn check_capacity_for(
    status: Status,
    capacity: crate::control::protocol::tabs::MachineCapacity,
) -> Result<()> {
    if matches!(status, Status::Stopped | Status::Failed(_)) && capacity.available == 0 {
        return Err(Error::Capacity {
            in_use: capacity.in_use,
            limit: capacity.limit,
        });
    }
    Ok(())
}

/// A new view on machine `name`, started if it is not running.
#[cfg(target_os = "macos")]
pub(crate) fn view(name: &Name, cx: &mut App) -> Result<View> {
    let view = apple::MachineView::new(name.clone())?;
    with(name, |machine| {
        if let Some(live) = machine.phase.live() {
            view.attach(live.auto_resize());
        }
        machine.views.push(view.clone());
    });
    start(name, cx);
    Ok(view)
}

/// Forgets `view`, whose tab closed. The machine goes on running, and draws
/// no frames once no view shows it.
#[cfg(target_os = "macos")]
pub(crate) fn release(view: &View) {
    MACHINES.with(|machines| {
        for (name, machine) in machines.borrow_mut().iter_mut() {
            let before = machine.views.len();
            machine.views.retain(|held| !std::ptr::eq(&**held, &**view));
            if machine.views.len() < before
                && machine.views.is_empty()
                && machine.phase.live().is_some()
            {
                apple::send(&protocol::Request::Unwatch {
                    name: name.as_str().to_owned(),
                });
            }
        }
    });
    view.detach();
}

/// The views on the machine the service calls `name`. Taken out first: a view
/// that draws or takes the pointer may call back in here.
#[cfg(target_os = "macos")]
fn views(name: &str) -> Vec<View> {
    let Ok(name) = Name::try_from(name.to_owned()) else {
        return Vec::new();
    };
    MACHINES.with(|machines| {
        machines
            .borrow()
            .get(&name)
            .filter(|machine| machine.phase.live().is_some())
            .map(|machine| machine.views.clone())
            .unwrap_or_default()
    })
}

#[cfg(target_os = "macos")]
pub(super) fn show_frame(name: &str, surface: &objc2::runtime::AnyObject) {
    for view in views(name) {
        view.show(surface);
    }
}

#[cfg(target_os = "macos")]
pub(super) fn show_cursor(event: &protocol::Event, picture: Option<&[u8]>) {
    if let protocol::Event::Cursor { name, .. } = event {
        for view in views(name) {
            view.take_cursor(event, picture);
        }
    }
}

/// Follows what the service says of a machine, which may be one that ran
/// since before the app started.
#[cfg(target_os = "macos")]
pub(super) fn heard(machine: &protocol::Machine, cx: &mut App) {
    use super::metadata::GuestOs;
    use protocol::{Guest, State};
    let Ok(name) = Name::try_from(machine.name.clone()) else {
        return;
    };
    let (older, known) = with(&name, |entry| {
        let older = machine.revision < entry.revision;
        entry.revision = entry.revision.max(machine.revision);
        (older, entry.phase.live().cloned())
    });
    if older {
        return;
    }
    let phase = match &machine.state {
        State::Stopped if known.is_some() => Phase::Stopped,
        State::Failed { message } if known.is_some() => {
            return fail(&name, &Error::Framework(message.clone()), cx);
        }
        State::Stopped | State::Failed { .. } => return,
        State::Starting | State::Running | State::Saving => {
            let adopted = known.is_none();
            let live = known.unwrap_or_else(|| {
                let (os, capabilities) = match machine.guest {
                    Guest::Macos => (GuestOs::Macos, MachineCapabilities::macos()),
                    Guest::Linux => (GuestOs::Linux, MachineCapabilities::linux_apple()),
                };
                Live {
                    vm: HostVm::new(name.clone()),
                    os,
                    capabilities,
                    fit: machine.fit,
                }
            });
            if adopted {
                tracing::info!(%name, "Machine was already running");
                adopt(&name, &live, cx);
            }
            match machine.state {
                State::Running => Phase::Running(live),
                State::Saving => Phase::Saving(live),
                _ => Phase::Starting(Some(live)),
            }
        }
    };
    set_phase(&name, phase, cx);
}

/// Takes up a machine that ran before the app knew of it.
#[cfg(target_os = "macos")]
fn adopt(name: &Name, live: &Live, cx: &mut App) {
    agent::reset_frame_capability(name);
    super::stream::reset_capability(name.as_str(), cx);
    for view in with(name, |machine| machine.views.clone()) {
        view.attach(live.auto_resize());
    }
    if live.os == super::metadata::GuestOs::Linux {
        super::readiness::begin(name, cx);
    }
}

/// The service ended, and with it every machine it had.
#[cfg(target_os = "macos")]
pub(super) fn service_lost(cx: &mut App) {
    let live: Vec<Name> = MACHINES.with(|machines| {
        let mut machines = machines.borrow_mut();
        // Its next run counts from the start.
        for machine in machines.values_mut() {
            machine.revision = 0;
        }
        machines
            .iter()
            .filter(|(_, machine)| machine.phase.live().is_some())
            .map(|(name, _)| name.clone())
            .collect()
    });
    for name in live {
        fail(&name, &Error::Service(sheprd_vm::Error::Lost), cx);
    }
}

/// Records what machine `name` does now, and redraws what shows it. A machine
/// that stopped leaves its views.
fn set_phase(name: &Name, phase: Phase, cx: &mut App) {
    with(name, |machine| {
        #[cfg(target_os = "macos")]
        if machine.phase.live().is_some() && phase.live().is_none() {
            for view in &machine.views {
                view.detach();
            }
        }
        machine.phase = phase;
    });
    cx.refresh_windows();
}

fn fail(name: &Name, error: &Error, cx: &mut App) {
    tracing::warn!(%name, %error, "Machine failed");
    let message = crate::i18n::Localize::localize(error);
    set_phase(name, Phase::Failed(message), cx);
}

pub(crate) fn install_quit(cx: &mut App) {
    APP.with(|app| {
        app.get_or_init(|| cx.to_async());
    });
    quit::install(cx);
    // A machine may run since before the app started.
    #[cfg(target_os = "macos")]
    if !ADOPTING.replace(true) {
        cx.spawn(async move |cx: &mut AsyncApp| {
            if let Err(error) = apple::adopt(false, cx).await {
                tracing::warn!(%error, "Cannot ask the machine service for its machines");
            }
        })
        .detach();
    }
}

/// Starts machine `name` unless it is already on its way, resuming it if it
/// was saved. A failure shows through [`status`].
pub(crate) fn start(name: &Name, cx: &mut App) {
    let free = with(name, |machine| {
        matches!(machine.phase, Phase::Stopped | Phase::Failed(_))
    });
    if !free || !startable(name) {
        return;
    }
    if let Err(error) = check_capacity(name) {
        return fail(name, &error, cx);
    }
    install_quit(cx);
    set_phase(name, Phase::Starting(None), cx);
    let name = name.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // Reading a machine's files prepares them for a boot, so one that
        // runs already must be known by then.
        #[cfg(target_os = "macos")]
        {
            let adopted = apple::adopt(true, cx).await;
            let live = with(&name, |machine| machine.phase.live().is_some());
            match adopted {
                _ if live => return,
                Ok(()) => {}
                Err(error) => return cx.update(|cx| fail(&name, &error, cx)),
            }
        }
        let bundle = cx
            .background_executor()
            .spawn({
                let name = name.clone();
                async move { Bundle::read(&name) }
            })
            .await;
        cx.update(|cx| {
            // A quit or a delete came while the files were read. Nothing runs
            // yet, so the start just ends here.
            if !startable(&name) {
                return set_phase(&name, Phase::Stopped, cx);
            }
            if let Some(bundle) = bundle.as_ref().ok()
                && let Some(opening) = bundle.guide
            {
                super::guide::begin_for(&name, bundle.guest.os, opening, cx);
            }
            let watch_linux = bundle
                .as_ref()
                .is_ok_and(|bundle| bundle.guest.os == super::metadata::GuestOs::Linux);
            if let Err(error) = bundle.and_then(|bundle| build(&name, &bundle, cx)) {
                fail(&name, &error, cx);
            } else if watch_linux {
                super::readiness::begin(&name, cx);
            }
        });
    })
    .detach();
}

/// Total RAM (in GiB) committed to currently active guests other than `excluding`.
#[cfg(target_os = "linux")]
fn allocated_memory_gib(excluding: &Name) -> u32 {
    MACHINES.with(|machines| {
        machines
            .borrow()
            .iter()
            .filter(|(other, _)| *other != excluding)
            .filter_map(|(_, entry)| entry.phase.live())
            .fold(0u32, |acc, live| {
                acc.saturating_add(u32::from(live.memory_gib))
            })
    })
}

/// Builds machine `name` from `bundle`, shows it in the views waiting for it,
/// and boots or resumes it.
fn build(name: &Name, bundle: &Bundle, cx: &mut App) -> Result<()> {
    agent::reset_frame_capability(name);
    super::stream::reset_capability(name.as_str(), cx);
    #[cfg(target_os = "linux")]
    super::Limits::host_check_memory_budget(
        allocated_memory_gib(name),
        bundle.settings.memory_gib,
    )?;
    #[cfg(target_os = "linux")]
    let vm = HostVm::create(name.clone(), bundle)?;
    #[cfg(target_os = "macos")]
    let (vm, spec) = (HostVm::new(name.clone()), apple::spec(name, bundle)?);
    let live = Live {
        vm,
        os: bundle.guest.os,
        capabilities: bundle.capabilities(),
        #[cfg(target_os = "linux")]
        memory_gib: bundle.settings.memory_gib,
        fit: bundle.settings.display == Display::Fit,
    };
    set_phase(name, Phase::Starting(Some(live.clone())), cx);
    #[cfg(target_os = "macos")]
    {
        // What became of it otherwise arrives through `heard`.
        let failed = name.clone();
        live.vm.start(spec, cx.to_async(), move |error, cx| {
            if let Some(message) = error
                && with(&failed, |machine| machine.phase.live().is_some())
            {
                fail(&failed, &Error::Framework(message), cx);
            }
        });
        // After the start: the service has the machine by then.
        for view in with(name, |machine| machine.views.clone()) {
            view.attach(live.auto_resize());
        }
    }
    #[cfg(target_os = "linux")]
    boot(name, live, cx);
    Ok(())
}

#[cfg(target_os = "linux")]
fn boot(name: &Name, live: Live, cx: &mut App) {
    let vm = live.vm.clone();
    vm.start(cx.to_async(), started(name.clone(), live));
}

/// What ends a start.
#[cfg(target_os = "linux")]
fn started(name: Name, live: Live) -> impl FnOnce(Option<String>, &mut App) + 'static {
    move |error, cx| match error {
        None => set_phase(&name, Phase::Running(live), cx),
        Some(message) => fail(&name, &Error::Framework(message), cx),
    }
}

/// Saves machine `name` and stops it, so it next resumes where it was. One
/// that is not running has nothing to save. Returns an unsupported-capability
/// error if the guest/backend does not support save/restore.
pub(crate) fn suspend(name: &Name, cx: &mut App) -> Result<()> {
    let live = with(name, |machine| match &machine.phase {
        Phase::Running(live) => Some(live.clone()),
        _ => None,
    });
    let Some(live) = live else {
        return Ok(());
    };
    if !live.capabilities.save_restore {
        return Err(Error::UnsupportedCapability {
            name: name.clone(),
            capability: "save/restore",
        });
    }
    #[cfg(target_os = "macos")]
    {
        // Best-effort advisory preemption of any external MCP client before saving state.
        super::broker::notify_lifecycle(name);
        // What becomes of it arrives through `heard`.
        let name = name.clone();
        live.vm.suspend(cx.to_async(), move |error, _| {
            if let Some(message) = error {
                tracing::warn!(%name, %message, "Cannot save a machine");
            }
        });
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let _ = cx;
        Err(Error::UnsupportedCapability {
            name: name.clone(),
            capability: "save/restore",
        })
    }
}

/// Stops the machine at once, as a power cut would. `then` hears any refusal.
fn halt(live: &Live, cx: &mut App, then: impl FnOnce(Option<String>, &mut App) + 'static) {
    live.vm.stop(cx.to_async(), then);
}

/// Stops a machine whose graceful shutdown timed out.
#[cfg(target_os = "linux")]
fn force_stop(name: &Name, live: &Live, cx: &mut App) {
    let name = name.clone();
    halt(live, cx, move |error, cx| {
        if let Some(message) = error {
            tracing::warn!(%name, %message, "Cannot stop a machine");
        }
        set_phase(&name, Phase::Stopped, cx);
    });
}

/// Force-stops a running machine on app quit when save/restore is unavailable
/// and graceful shutdown did not complete in time.
#[cfg(target_os = "linux")]
pub(super) fn force_stop_running(name: &Name, cx: &mut App) {
    let live = with(name, |machine| match &machine.phase {
        Phase::Running(live) => Some(live.clone()),
        _ => None,
    });
    if let Some(live) = live {
        set_phase(name, Phase::Saving(live.clone()), cx);
        force_stop(name, &live, cx);
    }
}

/// Synchronously terminates every active Linux KVM guest during app quit so no
/// QEMU or `swtpm` process can outlive Sheprd.
#[cfg(target_os = "linux")]
pub(super) fn force_stop_all_sync() {
    let vms: Vec<HostVm> = MACHINES.with(|machines| {
        let mut map = machines.borrow_mut();
        let mut live_vms = Vec::new();
        for entry in map.values_mut() {
            if let Some(live) = entry.phase.live() {
                live_vms.push(live.vm.clone());
                entry.phase = Phase::Stopped;
            }
        }
        live_vms
    });
    std::thread::scope(|scope| {
        for vm in &vms {
            scope.spawn(move || vm.force_stop_sync());
        }
    });
}

/// Asks the guest to shut down, as its power button would. It may ask its
/// user first; the machine stops when it has, which the backend delegate hears.
pub(crate) fn shut_down(name: &Name, cx: &mut App) -> Result<()> {
    let live = with(name, |machine| machine.phase.live().cloned());
    let Some(live) = live else {
        return Ok(());
    };
    super::broker::notify_lifecycle(name);
    #[cfg(target_os = "macos")]
    {
        live.vm.request_stop(cx.to_async());
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let _ = cx;
        live.vm.request_stop()
    }
}

/// Stops machine `name` if it runs, then deletes everything it holds. Nothing
/// starts it meanwhile. `done` hears how that went.
pub(crate) fn delete(name: &Name, cx: &mut App, done: impl FnOnce(Result<()>, &mut App) + 'static) {
    if with(name, |machine| std::mem::replace(&mut machine.held, true)) {
        return done(Err(Error::Busy(name.clone())), cx);
    }
    let name = name.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        // Hold a preserving human lease across stop + folder deletion so
        // external MCP clients cannot reclaim or restart the VM mid-delete.
        let preempt_name = name.clone();
        let delete_hold = cx
            .background_executor()
            .spawn(async move { super::broker::preempt_for_delete(&preempt_name) })
            .await;
        let removed = match stop_for_delete(&name, cx).await {
            Ok(()) => {
                let name = name.clone();
                cx.background_executor()
                    .spawn(async move { store::delete(&name) })
                    .await
            }
            Err(error) => Err(error),
        };
        let deleted_ok = removed.is_ok();
        cx.background_executor()
            .spawn(async move { super::broker::release_delete_hold(delete_hold, deleted_ok) })
            .await;
        cx.update(|cx| {
            if removed.is_ok() {
                // Tabs still naming it keep their views, so a machine made
                // later under this name shows in them.
                MACHINES.with(|machines| {
                    if let Some(entry) = machines.borrow_mut().get_mut(&name) {
                        *entry = Entry {
                            #[cfg(target_os = "macos")]
                            views: std::mem::take(&mut entry.views),
                            ..Entry::default()
                        };
                    }
                });
                // A machine made later under this name starts its setup over.
                super::guide::forget(&name);
                super::readiness::forget(&name);
            } else {
                with(&name, |machine| machine.held = false);
            }
            cx.refresh_windows();
            done(removed, cx);
        });
    })
    .detach();
}

/// Keeps stopped machine `name` as image `image`. Nothing starts it meanwhile.
/// `done` hears how that went.
pub(crate) fn save_image(
    name: &Name,
    image: Name,
    cx: &mut App,
    done: impl FnOnce(Result<()>, &mut App) + 'static,
) {
    if status(name) != Status::Stopped
        || with(name, |machine| std::mem::replace(&mut machine.held, true))
    {
        return done(Err(Error::Busy(name.clone())), cx);
    }
    let name = name.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let source = name.clone();
        let saved = match still_stopped(&name, cx).await {
            Ok(()) => {
                cx.background_executor()
                    .spawn(async move { super::image::save(&source, &image) })
                    .await
            }
            Err(error) => Err(error),
        };
        cx.update(|cx| {
            with(&name, |machine| machine.held = false);
            done(saved, cx);
        });
    })
    .detach();
}

/// Fails if machine `name` turns out to run, since before the app knew.
async fn still_stopped(name: &Name, cx: &mut AsyncApp) -> Result<()> {
    #[cfg(target_os = "macos")]
    apple::adopt(false, cx).await?;
    #[cfg(target_os = "linux")]
    let _ = cx;
    if status(name) == Status::Stopped {
        Ok(())
    } else {
        Err(Error::Busy(name.clone()))
    }
}

/// Sees machine `name` stopped, as its disk stays open until then. A start or
/// a save in progress is waited out: the framework refuses to stop a machine
/// midway through one, and their completions would write over the phase.
async fn stop_for_delete(name: &Name, cx: &mut AsyncApp) -> Result<()> {
    #[cfg(target_os = "macos")]
    apple::adopt(false, cx).await?;
    let refusal = Rc::new(Cell::new(None));
    loop {
        if let Some(message) = refusal.take() {
            return Err(Error::Framework(message));
        }
        let next = with(name, |machine| match &machine.phase {
            Phase::Stopped | Phase::Failed(_) => None,
            Phase::Running(live) => Some(Some(live.clone())),
            Phase::Starting(_) | Phase::Saving(_) => Some(None),
        });
        match next {
            None => return Ok(()),
            Some(Some(live)) => cx.update(|cx| {
                // Saving, so that this stop is asked for once.
                set_phase(name, Phase::Saving(live.clone()), cx);
                let name = name.clone();
                let refusal = refusal.clone();
                halt(&live.clone(), cx, move |error, cx| {
                    let phase = match error {
                        None => Phase::Stopped,
                        Some(_) => Phase::Running(live),
                    };
                    refusal.set(error);
                    set_phase(&name, phase, cx);
                });
            }),
            Some(None) => cx.background_executor().timer(quit::POLL).await,
        }
    }
}

#[cfg(test)]
mod tests;
