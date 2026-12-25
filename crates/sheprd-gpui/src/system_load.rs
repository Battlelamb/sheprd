//! CPU, memory and GPU of each host the window lists, for the status bar and
//! the sidebar's host rows. Every host has its own worker thread sampling it every
//! couple of seconds: this machine through `sysinfo`, a remote host over one
//! SSH shell (PowerShell on a Windows host), and a WSL distribution over one
//! `wsl.exe` shell, kept open between samples. The UI thread only starts and stops
//! workers and takes their samples on later ticks, so a slow or unreachable
//! host never blocks rendering or delays another host.
// i18n: migrated

mod error;
mod gpu;
mod hosted;
mod render;
mod sample;
mod windows;

#[cfg(test)]
mod tests;

pub(crate) use error::Error;
// A host's load as data, for the layouts that draw it themselves.
pub(crate) use hosted::host_load;

use crate::{
    Result,
    host_feed::{self, Feed, Reader},
    usage::{Host, Shell},
    windows_host::Session as WindowsSession,
};
pub(crate) use render::{
    CPU_WARN, DISK_WARN, GPU_WARN, MEMORY_WARN, SidebarColumns, VRAM_WARN, disk_line, gauges,
    gpu_line, line, severity, storage, tooltip, uptime,
};
// The control socket reads samples too.
pub(crate) use sample::Sample;
// Settings' live preview and tests build samples with a GPU or disk.
pub(crate) use gpu::Gpu;
pub(crate) use sample::{Disk, Memory};
use sample::{Os, Ticks};
use sheprd_remote_control::disk::HomeDisk;
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(2);
/// A host that could not be reached is tried again after this long.
const RETRY: Duration = Duration::from_secs(30);
/// macOS hosts spend one second of this measuring CPU.
const STEP_TIMEOUT: Duration = Duration::from_secs(10);
/// CPU samples kept for the sparklines.
pub(crate) const HISTORY: usize = 16;
/// Each host takes a thread and a shell kept open. A fleet of dozens of
/// hosts all get one; an unbounded endpoint list still cannot start more.
const HOST_LIMIT: usize = 64;

/// Where samples come from.
enum Source {
    Local {
        /// Boxed: far larger than a remote shell's state.
        system: Box<sysinfo::System>,
        /// CPU usage is measured between two refreshes, so the first has none.
        primed: bool,
        disk: HomeDisk,
        gpu: gpu::Local,
    },
    Remote {
        shell: Shell,
        os: Os,
        ticks: Option<Ticks>,
    },
    /// A demo host: made-up numbers that move, from no machine.
    Demo {
        /// Samples taken, which set where the numbers are.
        count: u32,
    },
    /// A Windows SSH host, through PowerShell.
    Windows {
        session: WindowsSession,
        target: String,
        /// Whether the session's script probes the GPU.
        gpu: bool,
        ticks: Option<Ticks>,
    },
}

impl Source {
    /// `windows` is whether `host` answered as a Windows host before, so a
    /// reconnect goes straight to PowerShell. `gpu` is whether a Windows
    /// host's script probes its cards.
    fn open(host: &Host, windows: bool, gpu: bool) -> Result<Self> {
        match host {
            // The demo samples no machine, its own computer included.
            Host::Demo => Ok(Self::Demo { count: 0 }),
            Host::Local if crate::demo::active() => Ok(Self::Demo { count: 0 }),
            Host::Local => Ok(Self::Local {
                system: Box::new(sysinfo::System::new()),
                primed: false,
                disk: HomeDisk::open(),
                gpu: gpu::Local::open(),
            }),
            Host::Ssh(target) if windows => Self::windows(target, gpu),
            // A Windows host's `cmd.exe` or PowerShell cannot start `/bin/sh`,
            // and Git Bash there names itself `MINGW64_NT-…`, which no POSIX
            // step reads; either is then tried through PowerShell. When that
            // fails too, the POSIX failure is the one reported.
            Host::Ssh(target) => Self::remote(Shell::connect(target).map_err(crate::Error::from))
                .or_else(|posix| Self::windows(target, gpu).map_err(|_| posix)),
            // A distribution is sampled as a Linux host, through `wsl.exe`.
            Host::Wsl(distro) => {
                Self::remote(Shell::connect_wsl(distro).map_err(crate::Error::from))
            }
            #[cfg(all(feature = "azure", unix))]
            Host::Azure { account, id } => Self::remote(azure_shell(account, id)),
            // A remote shell needs a Unix client, as an SSH host's does.
            #[cfg(all(feature = "azure", not(unix)))]
            Host::Azure { .. } => Err(crate::Error::CloudHostUnsupported),
        }
    }

    fn remote(shell: Result<Shell>) -> Result<Self> {
        let mut shell = shell.map_err(remote)?;
        let uname = shell.run("uname -s", STEP_TIMEOUT).map_err(remote)?;
        let os = Os::from_uname(&uname.stdout)
            .ok_or_else(|| Error::Unsupported(uname.stdout.trim().chars().take(32).collect()))?;
        Ok(Self::Remote {
            shell,
            os,
            ticks: None,
        })
    }

    /// A Windows host's PowerShell, which must give one answer that reads as
    /// a sample before it counts as one: an SSH failure, or a host with no
    /// PowerShell, gives none. Answers come a period apart, so its counters
    /// measure CPU usage up to the next.
    fn windows(target: &str, gpu: bool) -> Result<Self> {
        let mut session = WindowsSession::connect(target, &windows::script(gpu)).map_err(remote)?;
        let text = session.sample(STEP_TIMEOUT).map_err(remote)?;
        let ticks = sample::parse(&text, None)?.ticks;
        Ok(Self::Windows {
            session,
            target: target.to_owned(),
            gpu,
            ticks,
        })
    }

    /// `gpu` probes the host's cards too; without it no GPU tool runs.
    fn sample(&mut self, gpu: bool) -> Result<Sample> {
        match self {
            Self::Demo { count } => {
                *count = count.wrapping_add(1);
                Ok(demo_sample(*count))
            }
            Self::Local {
                system,
                primed,
                disk,
                gpu: cards,
            } => {
                system.refresh_cpu_usage();
                system.refresh_memory();
                let cpu = std::mem::replace(primed, true)
                    .then(|| system.global_cpu_usage().clamp(0., 100.));
                let load = sysinfo::System::load_average();
                Ok(Sample {
                    cpu,
                    memory: Some(Memory {
                        used: system.used_memory(),
                        total: system.total_memory(),
                    })
                    .filter(|memory| memory.total > 0),
                    cores: u32::try_from(system.cpus().len())
                        .ok()
                        .filter(|cores| *cores > 0),
                    // Windows keeps no load average; sysinfo reports zeros.
                    load: (!cfg!(windows)).then_some([
                        load.one as f32,
                        load.five as f32,
                        load.fifteen as f32,
                    ]),
                    disk: disk.sample(),
                    uptime: Some(sysinfo::System::uptime()).filter(|seconds| *seconds > 0),
                    gpu: if gpu { cards.sample() } else { None },
                })
            }
            Self::Remote { shell, os, ticks } => {
                let output = shell.run(&os.command(gpu), STEP_TIMEOUT).map_err(remote)?;
                let answer = sample::parse(&output.stdout, *ticks)?;
                *ticks = answer.ticks;
                Ok(answer.sample)
            }
            Self::Windows {
                session,
                target,
                gpu: probing,
                ticks,
            } => {
                // The script knows whether to probe the GPU from its start.
                if *probing != gpu {
                    *session =
                        WindowsSession::connect(target, &windows::script(gpu)).map_err(remote)?;
                    *probing = gpu;
                }
                let text = session.sample(STEP_TIMEOUT).map_err(remote)?;
                let answer = sample::parse(&text, *ticks)?;
                *ticks = answer.ticks;
                Ok(answer.sample)
            }
        }
    }
}

/// A demo host's `count`th sample: busy, with CPU rising and falling as
/// agents work, and plenty of memory and disk.
fn demo_sample(count: u32) -> Sample {
    const GIB: u64 = 1 << 30;
    let wave = [38., 52., 71., 64., 47., 58., 83., 66.];
    Sample {
        cpu: Some(wave[count as usize % wave.len()]),
        memory: Some(Memory {
            used: 21 * GIB + u64::from(count % 5) * GIB / 2,
            total: 64 * GIB,
        }),
        cores: Some(12),
        load: Some([4.2, 3.8, 3.1]),
        disk: Some(Disk {
            available: 412 * GIB,
            total: 1024 * GIB,
        }),
        uptime: Some(9 * 86_400 + 3_600),
        gpu: None,
    }
}

/// An Azure machine's `sh`, through the command its connection uses; see
/// `crate::azure::monitor_command`.
#[cfg(all(feature = "azure", unix))]
fn azure_shell(account: &str, id: &str) -> Result<Shell> {
    let mut command = crate::azure::monitor_command(account, id)?;
    command
        .arg("exec /bin/sh -s")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    Ok(Shell::start(command)?)
}

fn remote(error: impl Into<crate::Error>) -> crate::Error {
    Error::Remote(Box::new(error.into())).into()
}

/// Tells a worker to stop, waking it from its wait between samples. The
/// listening-port scanners stop the same way.
#[derive(Default)]
pub(crate) struct Stop {
    stopped: Mutex<bool>,
    changed: Condvar,
}

impl Stop {
    pub(crate) fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.changed.notify_all();
    }

    pub(crate) fn stopped(&self) -> bool {
        *self.stopped.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits until `due`; false once stopped.
    pub(crate) fn wait(&self, due: Instant) -> bool {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if *stopped {
                return false;
            }
            let now = Instant::now();
            if now >= due {
                return true;
            }
            stopped = self
                .changed
                .wait_timeout(stopped, due - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Every host's sampler, shared by the windows that show it.
static FEEDS: std::sync::LazyLock<host_feed::Pool<Host, Sample>> =
    std::sync::LazyLock::new(host_feed::Pool::default);

/// Whether each window's samplers should probe GPUs, by window, read before
/// each sample so turning `show_gpu_load` on or off needs no new worker. A
/// worker probes while any window asks: a window whose settings have not
/// caught up yet (a reload waits while it shows Themes) cannot turn the GPU
/// off for the others.
static GPU: std::sync::LazyLock<Mutex<HashMap<u64, bool>>> =
    std::sync::LazyLock::new(Mutex::default);

fn gpu_wanted() -> bool {
    GPU.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .any(|wanted| *wanted)
}

fn spawn(host: Host) -> Option<Reader<Sample>> {
    FEEDS.read(&host.clone(), 4, move |feed| {
        let spawned = thread::Builder::new()
            .name("herdr-system-load".into())
            .spawn(move || run(&host, &feed));
        if let Err(error) = &spawned {
            tracing::warn!(category = "system-load", %error, "could not start a CPU and memory worker");
        }
        spawned.is_ok()
    })
}

fn run(host: &Host, feed: &Feed<Sample>) {
    let mut source: Option<Source> = None;
    // Once a host answers through PowerShell it stays a Windows host.
    let mut windows = false;
    loop {
        let gpu = gpu_wanted();
        let opened = match source.take() {
            Some(source) => Ok(source),
            None => Source::open(host, windows, gpu),
        };
        let result = opened.and_then(|mut opened| {
            windows |= matches!(opened, Source::Windows { .. });
            let sample = opened.sample(gpu);
            // A failed remote step leaves the shell unusable; reconnect.
            if sample.is_ok() || matches!(opened, Source::Local { .. }) {
                source = Some(opened);
            }
            sample
        });
        if let Ok(sample) = &result {
            crate::capacity::record(host, sample, std::time::SystemTime::now());
        }
        let due = Instant::now() + if result.is_ok() { INTERVAL } else { RETRY };
        if !feed.publish(result) || !feed.wait(due) {
            return;
        }
    }
}

/// One host's samples: the latest, and recent CPU and GPU usage for
/// sparklines.
#[derive(Default)]
pub(crate) struct Reading {
    latest: Option<Sample>,
    /// Recent CPU usage, oldest first.
    history: VecDeque<f32>,
    /// Recent GPU usage, oldest first; empty on a host without one.
    gpu_history: VecDeque<f32>,
    /// Why the latest sample failed; the last good one stays shown.
    error: Option<String>,
}

impl Reading {
    /// A reading that took `samples` in order, for drawing without a host.
    pub fn sampled(samples: impl IntoIterator<Item = Sample>) -> Self {
        let mut reading = Self::default();
        for sample in samples {
            reading.apply(&Ok(sample));
        }
        reading
    }

    pub fn latest(&self) -> Option<&Sample> {
        self.latest.as_ref()
    }

    pub fn history(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.history.iter().copied()
    }

    pub fn gpu_history(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.gpu_history.iter().copied()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Takes a worker's answer. True when it changes what a host shows at
    /// a glance: its first sample, or a failure starting or ending; a newer
    /// sample of a host already shown is not.
    fn apply(&mut self, result: &Result<Sample>) -> bool {
        let first = self.latest.is_none();
        let failed = self.error.is_some();
        match result {
            Ok(sample) => {
                let sample = *sample;
                push(&mut self.history, sample.cpu);
                match sample.gpu {
                    Some(gpu) => push(&mut self.gpu_history, gpu.busy),
                    // A card that stops answering takes its graph with it.
                    None => self.gpu_history.clear(),
                }
                self.latest = Some(sample);
                self.error = None;
            }
            Err(error) => {
                // The display boundary: the cause says what went wrong remotely.
                self.error = Some(crate::i18n::errors::with_causes(error));
            }
        }
        (first && self.latest.is_some()) || failed != self.error.is_some()
    }
}

/// Keeps the last [`HISTORY`] values.
fn push(history: &mut VecDeque<f32>, value: Option<f32>) {
    let Some(value) = value else {
        return;
    };
    if history.len() == HISTORY {
        history.pop_front();
    }
    history.push_back(value);
}

#[derive(Default)]
struct Monitor {
    /// None once its thread could not start.
    worker: Option<Reader<Sample>>,
    reading: Reading,
}

/// Every sampled host's reading, keyed by host.
pub(crate) struct SystemLoad {
    /// Which window's wish [`GPU`] holds.
    id: u64,
    monitors: HashMap<Host, Monitor>,
    /// Newer samples taken since [`Self::poll`] last reported a change.
    pending: bool,
    /// When [`Self::poll`] last reported newer samples.
    reported: Option<Instant>,
}

impl Default for SystemLoad {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            monitors: HashMap::new(),
            pending: false,
            reported: None,
        }
    }
}

impl Drop for SystemLoad {
    fn drop(&mut self) {
        GPU.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl SystemLoad {
    pub fn get(&self, host: &Host) -> Option<&Reading> {
        self.monitors.get(host).map(|monitor| &monitor.reading)
    }

    /// Records `sample` for `host` as if its worker had answered; no worker
    /// is started for it.
    #[cfg(any(test, feature = "integration-test"))]
    pub fn record(&mut self, host: Host, sample: Sample) {
        self.monitors
            .entry(host)
            .or_default()
            .reading
            .apply(&Ok(sample));
    }

    /// Samples exactly `hosts` (at most [`HOST_LIMIT`]): starts workers for
    /// new ones, stops and forgets the rest, and takes finished samples.
    /// `gpu` has them probe GPUs from their next sample on. Returns whether
    /// the window should draw again.
    ///
    /// Every host samples on its own clock, so with many hosts a sample
    /// lands every few frames. Newer samples of hosts already shown are
    /// therefore reported at most once per [`INTERVAL`], drawing them all
    /// together; a host added, dropped, answering for the first time, or
    /// starting or ending a failure is reported at once.
    pub fn poll(&mut self, hosts: impl IntoIterator<Item = Host>, gpu: bool) -> bool {
        self.poll_at(hosts, gpu, Instant::now())
    }

    fn poll_at(&mut self, hosts: impl IntoIterator<Item = Host>, gpu: bool, now: Instant) -> bool {
        GPU.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.id, gpu);
        let wanted: Vec<Host> = hosts.into_iter().take(HOST_LIMIT).collect();
        let before = self.monitors.len();
        self.monitors.retain(|host, _| wanted.contains(host));
        let mut changed = self.monitors.len() != before;
        for host in wanted {
            self.monitors
                .entry(host)
                .or_insert_with_key(|host| Monitor {
                    worker: spawn(host.clone()),
                    reading: Reading::default(),
                });
        }
        for monitor in self.monitors.values_mut() {
            while let Some(worker) = &monitor.worker {
                match worker.try_recv() {
                    Ok(result) => {
                        changed |= monitor.reading.apply(&result);
                        self.pending = true;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => monitor.worker = None,
                }
            }
        }
        let due = self
            .reported
            .is_none_or(|at| now.saturating_duration_since(at) >= INTERVAL);
        if self.pending && (changed || due) {
            self.pending = false;
            self.reported = Some(now);
            changed = true;
        }
        changed
    }
}
