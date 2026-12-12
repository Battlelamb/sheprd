//! Keeping this computer's library current: each connected machine's is
//! pulled over the host command transport Traces uses, one bounded job per
//! machine, and every window learns of a change by its sequence. Copies stay
//! on the machine they were made on until someone opens one.
use super::Error;
use crate::{
    chat::visual::{self, Drawn},
    teleport::Host,
    traces::replication::Wanted,
};
use sheprd_client::ScriptLimits;
use sheprd_library::{Item, Library, MAX_COPY, Purged, sync};
use std::{
    collections::BTreeMap,
    io::Read as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

const CONCURRENT: usize = 4;
const INTERVAL: Duration = Duration::from_secs(30);
const CATCH_UP: Duration = Duration::from_secs(1);
/// A machine whose `sheprd-acp` predates the library answers no sooner.
const RETRY: Duration = Duration::from_secs(300);
const IDLE: Duration = Duration::from_secs(30);
/// Pages read by one job.
const ROUNDS: usize = 8;
/// The largest picture file read to be shown in a chat.
const MAX_PICTURE: u64 = 128 * 1024 * 1024;
const TICK: Duration = Duration::from_secs(1);

struct Peer {
    host: Host,
    label: String,
    next: Instant,
    error: Option<Arc<Error>>,
    job: Option<Job>,
}

struct Job {
    cancelled: Arc<AtomicBool>,
    result: mpsc::Receiver<Result<bool, Error>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// A connected machine, as a job reaches it.
#[derive(Clone)]
pub(crate) struct Remote {
    pub(crate) host: Host,
    pub(crate) label: String,
    pub(crate) route: String,
}

pub(crate) struct Service {
    /// This computer, as its own items name it.
    here: Arc<OnceLock<String>>,
    path: PathBuf,
    peers: BTreeMap<String, Peer>,
    /// Moves when a peer's error changes, which no sequence shows.
    reports: u64,
    /// Which machine each route has reached, by Traces' id for it.
    routes: Arc<Mutex<Vec<(String, String)>>>,
    sequence: Arc<AtomicI64>,
    stop: Arc<AtomicBool>,
}

impl gpui::Global for Service {}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Service {
    pub(crate) fn install(cx: &mut gpui::App) {
        let Some(path) = sheprd_library::path() else {
            return;
        };
        let service = Self::new(path);
        let (path, sequence) = (service.path.clone(), service.sequence.clone());
        let (routes, stop) = (service.routes.clone(), service.stop.clone());
        let here = service.here.clone();
        // A demo has no chats from before it, and starts no Git.
        let import = !crate::demo::active();
        let started = std::thread::Builder::new()
            .name("sheprd-library".into())
            .spawn(move || {
                if let Some(host) = sheprd_library::local::host() {
                    let _ = here.set(host.id);
                }
                if import {
                    import_kept(path.clone());
                }
                watch(&path, &sequence, &routes, &stop);
            });
        if let Err(error) = started {
            tracing::warn!(%error, "library watcher did not start");
        }
        cx.set_global(service);
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                cx.update(|cx| {
                    use gpui::BorrowAppContext as _;
                    let wanted = crate::traces::replication::wanted(cx);
                    cx.update_global::<Self, _>(|service, _| service.poll(wanted));
                });
            }
        })
        .detach();
    }

    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            here: Arc::default(),
            path,
            peers: BTreeMap::new(),
            reports: 0,
            routes: Arc::default(),
            sequence: Arc::new(AtomicI64::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Changes when the library or a machine's report does.
    pub(crate) fn generation(&self) -> (i64, u64) {
        (self.sequence.load(Ordering::Acquire), self.reports)
    }

    /// The machines whose library could not be read, with why.
    pub(crate) fn failures(&self) -> Vec<(String, Arc<Error>)> {
        self.peers
            .values()
            .filter_map(|peer| Some((peer.label.clone(), peer.error.clone()?)))
            .collect()
    }

    /// The machines connected now.
    pub(crate) fn remotes(&self) -> Vec<Remote> {
        self.peers
            .iter()
            .map(|(route, peer)| Remote {
                host: peer.host.clone(),
                label: peer.label.clone(),
                route: route.clone(),
            })
            .collect()
    }

    /// Whether `host` is this computer.
    pub(crate) fn is_here(&self, host: &str) -> bool {
        self.here.get().is_some_and(|here| here == host)
    }

    #[cfg(test)]
    pub(super) fn set_here(&self, host: &str) {
        let _ = self.here.set(host.to_owned());
    }

    /// The route to the machine `host` names, if one reached it.
    pub(crate) fn route_to(&self, host: &str) -> Option<String> {
        self.routes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|(_, id)| id == host)
            .map(|(route, _)| route.clone())
    }

    fn poll(&mut self, wanted: BTreeMap<String, Wanted>) {
        let now = Instant::now();
        let before = self.peers.len();
        // Dropping a detached machine cancels its job.
        self.peers.retain(|route, _| wanted.contains_key(route));
        if before != self.peers.len() {
            self.reports += 1;
        }
        for (route, wanted) in wanted {
            let peer = self.peers.entry(route).or_insert_with(|| Peer {
                host: wanted.host.clone(),
                label: String::new(),
                next: now,
                error: None,
                job: None,
            });
            peer.host = wanted.host;
            peer.label = wanted.label;
        }
        for (route, peer) in &mut self.peers {
            let Some(job) = &peer.job else { continue };
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => continue,
                Err(mpsc::TryRecvError::Disconnected) => Err(Error::WorkerStopped),
            };
            peer.job = None;
            let failed = peer.error.is_some();
            match result {
                Ok(more) => {
                    peer.error = None;
                    peer.next = now
                        + if more {
                            CATCH_UP
                        } else {
                            crate::stagger::period(route, INTERVAL)
                        };
                }
                Err(error) => {
                    tracing::debug!(%error, "library pull failed");
                    peer.error = Some(Arc::new(error));
                    peer.next = now + RETRY;
                }
            }
            if failed != peer.error.is_some() {
                self.reports += 1;
            }
        }
        let running = self
            .peers
            .values()
            .filter(|peer| peer.job.is_some())
            .count();
        let mut due: Vec<_> = self
            .peers
            .iter_mut()
            .filter(|(_, peer)| peer.job.is_none() && now >= peer.next)
            .collect();
        due.sort_by_key(|(_, peer)| peer.next);
        for (route, peer) in due.into_iter().take(CONCURRENT.saturating_sub(running)) {
            let cancelled = Arc::new(AtomicBool::new(false));
            let (sender, result) = mpsc::sync_channel(1);
            let (path, host, route, flag) = (
                self.path.clone(),
                peer.host.clone(),
                route.clone(),
                cancelled.clone(),
            );
            let started = std::thread::Builder::new()
                .name("library-pull".into())
                .spawn(move || {
                    let _ = sender.send(pull(&path, &host, &route, &flag));
                });
            match started {
                Ok(_) => peer.job = Some(Job { cancelled, result }),
                Err(_) => peer.next = now + RETRY,
            }
        }
    }
}

/// Takes in the chats kept before the library, which may take a while, so
/// what is already there shows meanwhile.
fn import_kept(path: PathBuf) {
    let started = std::thread::Builder::new()
        .name("library-import".into())
        .spawn(move || match sheprd_library::local::import_kept(&path) {
            Ok(0) => {}
            Ok(count) => tracing::info!(count, "imported earlier chats into the library"),
            Err(error) => tracing::warn!(%error, "earlier chats were not imported"),
        });
    if let Err(error) = started {
        tracing::warn!(%error, "library import did not start");
    }
}

/// Publishes the library's sequence and routes as this and other processes
/// change it. Chats write to it from their own process.
fn watch(
    path: &Path,
    sequence: &AtomicI64,
    routes: &Mutex<Vec<(String, String)>>,
    stop: &AtomicBool,
) {
    let mut library = None;
    while !stop.load(Ordering::Acquire) {
        if library.is_none() {
            library = Library::open_read_only(path).ok().flatten();
        }
        if let Some(open) = &library
            && publish(open, sequence, routes).is_err()
        {
            library = None;
        }
        std::thread::sleep(TICK);
    }
}

/// Leaves what windows look at: the routes first, so a window that sees a
/// change finds the machines it came from. They are read every time, as
/// reaching a machine whose items had come through another changes its route
/// alone, which no sequence shows.
pub(super) fn publish(
    library: &Library,
    sequence: &AtomicI64,
    routes: &Mutex<Vec<(String, String)>>,
) -> sheprd_library::Result<()> {
    let reached = library.routes()?;
    *routes.lock().unwrap_or_else(PoisonError::into_inner) = reached;
    sequence.store(library.sequence()?, Ordering::Release);
    Ok(())
}

fn script(args: &str) -> String {
    crate::chat::remote_program_script(&format!("library {args}")) // i18n: data
}

/// Runs `args` on `host`, taking at most `output` bytes.
fn ask(host: &Host, args: &str, output: u64, cancelled: &AtomicBool) -> Result<Vec<u8>, Error> {
    let mut answer = Vec::new();
    let limits = ScriptLimits { output, idle: IDLE };
    host.stream(
        &script(args),
        std::io::empty(),
        &mut answer,
        limits,
        cancelled,
    )?;
    Ok(answer)
}

fn pull(path: &Path, host: &Host, route: &str, cancelled: &AtomicBool) -> Result<bool, Error> {
    let mut library = Library::open(path)?;
    sync::pull(&mut library, route, ROUNDS, |replica, after| {
        let replica = replica.map_or_else(String::new, |id| format!(" --replica {id}"));
        ask(
            host,
            &format!("export --after {after}{replica}"),
            sync::MAX_BYTES as u64,
            cancelled,
        )
    })
}

/// The file of `item` under a name other programs can open, fetched from its
/// own machine when it is not here. Blocks.
pub(super) fn file(path: &Path, remotes: &[Remote], item: &Item) -> Result<PathBuf, Error> {
    let mut library = Library::open(path)?;
    held(&mut library, remotes, item, &AtomicBool::new(false))?;
    Ok(library.named_file(item.id)?)
}

/// The picture `item` at its full size, fetched as [`file`] is, unless
/// `cancelled` is set before it is decoded. Blocks.
pub(super) fn picture(
    path: &Path,
    remotes: &[Remote],
    item: &Item,
    cancelled: &AtomicBool,
) -> Result<Drawn, Error> {
    let file = held(&mut Library::open(path)?, remotes, item, cancelled)?;
    let file = std::fs::File::open(file).map_err(Error::Read)?;
    let mut bytes = Vec::new();
    file.take(MAX_PICTURE + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::Read)?;
    if bytes.len() as u64 > MAX_PICTURE {
        return Err(Error::Read(std::io::ErrorKind::FileTooLarge.into()));
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(Error::Cancelled);
    }
    Ok(visual::decode_file(bytes)?)
}

/// The library's own file for `item`, fetched from its own machine when it
/// is not here.
fn held(
    library: &mut Library,
    remotes: &[Remote],
    item: &Item,
    cancelled: &AtomicBool,
) -> Result<PathBuf, Error> {
    match library.file(item.id) {
        Ok((_, path)) => Ok(path),
        Err(sheprd_library::Error::OnHost { host }) => {
            let remote = library
                .routes_to(&item.host.id)?
                .into_iter()
                .find_map(|route| remotes.iter().find(|remote| remote.route == route))
                .ok_or(Error::NotConnected { host: host.clone() })?;
            if item.size.is_some_and(|size| size > MAX_COPY) || item.sha.is_none() {
                return Err(Error::TooLarge {
                    host,
                    path: item.path.clone().unwrap_or_default(),
                });
            }
            let bytes = ask(
                &remote.host,
                &format!("fetch {}", item.id),
                MAX_COPY,
                cancelled,
            )?;
            Ok(library.add_copy(item.id, &bytes)?)
        }
        Err(error) => Err(error.into()),
    }
}

/// What one machine's purge removed, or would; `None` names this computer.
pub(super) type Swept = (Option<String>, Result<Purged, Error>);

/// Removes the copies of everything sent before `before` on this computer,
/// when `local`, and on `remotes`, or counts them when `dry_run`. Blocks.
pub(super) fn purge(
    path: &Path,
    local: bool,
    remotes: &[Remote],
    before: i64,
    dry_run: bool,
) -> Vec<Swept> {
    let here = || -> Result<Purged, Error> {
        if dry_run {
            return Ok(match Library::open_read_only(path)? {
                Some(library) => library.purgeable(before)?,
                None => Purged::default(),
            });
        }
        Ok(Library::open(path)?.purge(before)?)
    };
    let there = |remote: &Remote| -> Result<Purged, Error> {
        let dry = if dry_run { " --dry-run" } else { "" };
        let answer = ask(
            &remote.host,
            &format!("purge --before {before}{dry}"),
            4096,
            &AtomicBool::new(false),
        )?;
        Ok(serde_json::from_slice(&answer)?)
    };
    std::thread::scope(|scope| {
        let jobs: Vec<_> = remotes
            .iter()
            .map(|remote| (remote, scope.spawn(move || there(remote))))
            .collect();
        let mut swept: Vec<Swept> = local.then(|| (None, here())).into_iter().collect();
        swept.extend(jobs.into_iter().map(|(remote, job)| {
            let result = job.join().unwrap_or(Err(Error::WorkerStopped));
            (Some(remote.label.clone()), result)
        }));
        swept
    })
}
