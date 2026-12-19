//! Making a virtual Mac from nothing: Apple's newest macOS for this Mac is
//! downloaded and installed onto a new machine's disk.
//!
//! One install runs at a time, owned by the app like the machines it makes,
//! so closing Settings leaves it running and reopening shows where it is.
//! The machine is built in a folder no listing reads and appears whole once
//! macOS is on it, opening with its setup guide. The download is kept until
//! then, so a failed or stopped try resumes it rather than starting over;
//! it is deleted once a machine is made, as it is tens of gigabytes.

#[cfg(target_os = "macos")]
use sheprd_machine_host::install::apple;
pub(crate) use sheprd_machine_host::install::linux;
#[cfg(target_os = "linux")]
pub(crate) use sheprd_machine_host::install::{custom, windows};
use sheprd_machine_host::install::{download, downloads, forget_other_downloads};
#[cfg(target_os = "macos")]
use sheprd_machine_host::install::{finish, prepare};

pub use sheprd_machine_host::install::Error;

use super::{Limits, Name, Result, configuration::new_identity_for, metadata::BootMetadata, store};
#[cfg(target_os = "macos")]
use super::{configuration::Bundle, store::AUXILIARY};
use crate::window::SheprdWindow;
#[cfg(target_os = "macos")]
use apple::Installing;
use download::Counter;
use gpui::{App, AsyncApp, WeakEntity};
use sheprd_machine_host::backend;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
use std::{
    cell::RefCell,
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

type Slot<T> = Arc<Mutex<Option<T>>>;

fn take_slot<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// How often progress is read and drawn.
const TICK: Duration = Duration::from_secs(1);

/// Where an install has got to.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Progress {
    /// Asking Apple which macOS this Mac runs best.
    Fetching,
    Downloading {
        version: String,
        done: u64,
        /// Zero until the server says.
        total: u64,
    },
    /// Checking the downloaded image's SHA-256 digest.
    Verifying { version: String },
    /// Laying out the machine's files.
    Preparing { version: String },
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Installing { version: String, fraction: f64 },
    /// Why it stopped, for the user. The download is kept for another try.
    Failed(String),
}

struct Current {
    name: Name,
    progress: Progress,
    counter: Arc<Counter>,
    #[cfg(target_os = "macos")]
    installing: Option<Installing>,
}

thread_local! {
    /// The install under way, the main thread's own as the machines are.
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

/// The installer owns a live virtual machine until it completes or cancels.
pub(super) fn occupies_slot() -> bool {
    #[cfg(target_os = "macos")]
    {
        CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .is_some_and(|current| current.installing.is_some())
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The install under way or the last one that failed: which machine, and
/// where it is.
pub(crate) fn progress() -> Option<(Name, Progress)> {
    CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .map(|current| (current.name.clone(), current.progress.clone()))
    })
}

/// Whether machine `name` is being made, so nothing else takes its name.
pub(crate) fn making(name: &Name) -> bool {
    progress().is_some_and(|(making, progress)| {
        making == *name && !matches!(progress, Progress::Failed(_))
    })
}

enum Target {
    #[cfg(target_os = "macos")]
    Macos,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Linux(String),
    #[cfg(target_os = "linux")]
    #[allow(dead_code)]
    Windows(PathBuf),
    #[cfg(target_os = "linux")]
    Custom(Option<PathBuf>),
}

/// Starts making machine `name` with the platform's default guest OS (macOS on
/// Apple silicon, Ubuntu Wayland on Linux KVM), and opens it in window `source`
/// once made. Returns `false` while another install runs.
pub(crate) fn begin(name: Name, source: WeakEntity<SheprdWindow>, cx: &mut App) -> bool {
    #[cfg(target_os = "macos")]
    {
        begin_target(name, Target::Macos, source, cx)
    }
    #[cfg(target_os = "linux")]
    {
        begin_linux(name, linux::DEFAULT_IMAGE_ID.to_owned(), source, cx)
    }
}

/// Starts making a Linux Wayland desktop machine `name` from pinned catalog
/// image `image_id`, and opens it in window `source` once staged and published.
/// Returns `false` while another install runs.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn begin_linux(
    name: Name,
    image_id: String,
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
) -> bool {
    begin_target(name, Target::Linux(image_id), source, cx)
}

/// Starts making a Windows 11 machine `name` on Linux KVM from user-supplied
/// installer ISO `iso_path`.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) fn begin_windows(
    name: Name,
    iso_path: PathBuf,
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
) -> bool {
    begin_target(name, Target::Windows(iso_path), source, cx)
}

/// Starts making a Custom QEMU/KVM machine `name` on Linux, optionally attaching
/// a read-only installer ISO.
#[cfg(target_os = "linux")]
pub(crate) fn begin_custom(
    name: Name,
    iso_path: Option<PathBuf>,
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
) -> bool {
    begin_target(name, Target::Custom(iso_path), source, cx)
}

fn begin_target(
    name: Name,
    target: Target,
    source: WeakEntity<SheprdWindow>,
    cx: &mut App,
) -> bool {
    let busy = CURRENT.with_borrow(|current| {
        current
            .as_ref()
            .is_some_and(|current| !matches!(current.progress, Progress::Failed(_)))
    });
    if busy {
        return false;
    }
    let counter = Arc::new(Counter::default());
    CURRENT.set(Some(Current {
        name: name.clone(),
        progress: Progress::Fetching,
        counter: counter.clone(),
        #[cfg(target_os = "macos")]
        installing: None,
    }));
    cx.refresh_windows();
    cx.spawn(async move |cx: &mut AsyncApp| {
        #[cfg(target_os = "linux")]
        let auto_open = !matches!(target, Target::Custom(None));
        #[cfg(not(target_os = "linux"))]
        let auto_open = true;
        let made = match target {
            #[cfg(target_os = "macos")]
            Target::Macos => run(&name, &counter, cx).await,
            Target::Linux(image_id) => run_linux(&name, &image_id, &counter, cx).await,
            #[cfg(target_os = "linux")]
            Target::Windows(iso_path) => run_windows(&name, iso_path, cx).await,
            #[cfg(target_os = "linux")]
            Target::Custom(iso_path) => run_custom(&name, iso_path, cx).await,
        };
        cx.update(|cx| {
            match made {
                Ok(()) => {
                    CURRENT.set(None);
                    if auto_open {
                        crate::browser::open_machine_in(&source, name.clone(), cx);
                    }
                }
                Err(error) => {
                    tracing::warn!(%name, %error, "Cannot make a machine");
                    let message = crate::i18n::Localize::localize(&error);
                    set(|current| {
                        #[cfg(target_os = "macos")]
                        {
                            current.installing = None;
                        }
                        current.progress = Progress::Failed(message);
                    });
                }
            }
            super::known::refresh(cx);
            cx.refresh_windows();
        });
    })
    .detach();
    true
}

/// Stops the install under way. It ends as failed, and keeps its download.
pub(crate) fn cancel() {
    CURRENT.with_borrow(|current| {
        if let Some(current) = current {
            current.counter.cancel.store(true, Ordering::Relaxed);
            #[cfg(target_os = "macos")]
            if let Some(installing) = &current.installing {
                installing.cancel();
            }
        }
    });
}

/// Forgets a failed install, so its row goes.
pub(crate) fn dismiss(cx: &mut App) {
    CURRENT.with_borrow_mut(|current| {
        if current
            .as_ref()
            .is_some_and(|current| matches!(current.progress, Progress::Failed(_)))
        {
            *current = None;
        }
    });
    cx.refresh_windows();
}

/// Shows `progress` for machine `name` as if an install had got there, for
/// tests of what draws it.
#[cfg(test)]
pub(crate) fn pretend(name: Name, progress: Progress) {
    CURRENT.set(Some(Current {
        name,
        progress,
        counter: Arc::default(),
        #[cfg(target_os = "macos")]
        installing: None,
    }));
}

fn set(change: impl FnOnce(&mut Current)) {
    CURRENT.with_borrow_mut(|current| {
        if let Some(current) = current {
            change(current);
        }
    });
}

fn cancelled(counter: &Counter) -> Result<()> {
    if counter.cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled.into());
    }
    Ok(())
}

/// Polls `slot` until something lands, calling `tick` between looks.
async fn settle<T>(slot: &Slot<T>, cx: &mut AsyncApp, mut tick: impl FnMut(&mut App)) -> T {
    loop {
        if let Some(value) = take_slot(slot) {
            return value;
        }
        cx.update(|cx| tick(cx));
        cx.background_executor().timer(TICK).await;
    }
}

#[cfg(target_os = "macos")]
async fn run(name: &Name, counter: &Arc<Counter>, cx: &mut AsyncApp) -> Result<()> {
    // Nothing waits on the answer but this, so Stop need not wait for it.
    let asked = apple::latest();
    let release = loop {
        if let Some(answer) = apple::take(&asked) {
            break answer?;
        }
        cancelled(counter)?;
        cx.background_executor().timer(TICK).await;
    };
    cancelled(counter)?;
    let image = downloads()?.join(format!("{}.ipsw", release.build)); // i18n: data
    let fetched: Slot<std::result::Result<(), Error>> = Arc::default();
    {
        let (url, path, counter, fetched) = (
            release.url.clone(),
            image.clone(),
            counter.clone(),
            fetched.clone(),
        );
        std::thread::Builder::new()
            .name("machine-download".into())
            .spawn(move || {
                forget_other_downloads(&path);
                let result = download::fetch(
                    &download::agent(),
                    &url,
                    &path,
                    download::INSTALL_ROOM,
                    &counter,
                );
                *fetched
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
            })
            .map_err(|source| download::file_error(&image, source))?;
    }
    let version = release.version.clone();
    settle(&fetched, cx, |cx| {
        set(|current| {
            current.progress = Progress::Downloading {
                version: version.clone(),
                done: counter.done.load(Ordering::Relaxed),
                total: counter.total.load(Ordering::Relaxed),
            };
        });
        cx.refresh_windows();
    })
    .await?;
    cancelled(counter)?;
    cx.update(|cx| {
        set(|current| {
            current.progress = Progress::Preparing {
                version: version.clone(),
            }
        });
        cx.refresh_windows();
    });
    let staging = {
        let (name, release) = (name.clone(), release.clone());
        cx.background_executor()
            .spawn(async move { prepare(&name, &release) })
            .await?
    };
    let folder = staging.path().to_owned();
    // A bundle is read only with its firmware storage in place.
    cx.update(|_| apple::create_auxiliary(&folder.join(AUXILIARY), &release.hardware))?;
    let bundle = {
        let folder = folder.clone();
        cx.background_executor()
            .spawn(async move { Bundle::read_in(&folder, false) })
            .await?
    };
    let done = cx.update(|cx| -> Result<_> {
        cancelled(counter)?;
        crate::machine::check_capacity(name)?;
        let installing = Installing::start(
            &*sheprd_vm::configuration::build(&super::backend::apple::spec(name, &bundle)?)?,
            &image,
        )?;
        let done = installing.done.clone();
        set(|current| current.installing = Some(installing));
        cx.refresh_windows();
        Ok(done)
    })?;
    settle(&done, cx, |cx| {
        let fraction = CURRENT.with_borrow(|current| {
            current
                .as_ref()
                .and_then(|current| current.installing.as_ref())
                .map_or(0., Installing::fraction)
        });
        set(|current| {
            current.progress = Progress::Installing {
                version: version.clone(),
                fraction,
            };
        });
        cx.refresh_windows();
    })
    .await
    .map_err(|error| match counter.cancel.load(Ordering::Relaxed) {
        true => Error::Cancelled,
        false => error,
    })?;
    cx.update(|_| set(|current| current.installing = None));
    let name = name.clone();
    cx.background_executor()
        .spawn(async move { finish(staging, &name, &image) })
        .await
}

#[allow(dead_code)] // Invoked by `begin_linux` (wired in Phase 5).
async fn run_linux(
    name: &Name,
    image_id: &str,
    counter: &Arc<Counter>,
    cx: &mut AsyncApp,
) -> Result<()> {
    let entry = linux::find(image_id)?;
    cancelled(counter)?;
    let image = downloads()?.join(linux::download_filename(entry));
    let version = format!("{} {}", entry.name, entry.version); // i18n: data
    let fetched: Slot<std::result::Result<(), Error>> = Arc::default();
    {
        let (url, path, counter, fetched) = (
            entry.url.to_owned(),
            image.clone(),
            counter.clone(),
            fetched.clone(),
        );
        std::thread::Builder::new()
            .name("machine-linux-download".into())
            .spawn(move || {
                forget_other_downloads(&path);
                let result = download::fetch(
                    &download::agent(),
                    &url,
                    &path,
                    download::LINUX_INSTALL_ROOM,
                    &counter,
                );
                *fetched
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(result);
            })
            .map_err(|source| download::file_error(&image, source))?;
    }
    settle(&fetched, cx, |cx| {
        set(|current| {
            current.progress = Progress::Downloading {
                version: version.clone(),
                done: counter.done.load(Ordering::Relaxed),
                total: counter.total.load(Ordering::Relaxed),
            };
        });
        cx.refresh_windows();
    })
    .await?;
    cancelled(counter)?;

    cx.update(|cx| {
        set(|current| {
            current.progress = Progress::Verifying {
                version: version.clone(),
            };
        });
        cx.refresh_windows();
    });
    {
        let (path, expected, counter) = (image.clone(), entry.sha256, counter.clone());
        cx.background_executor()
            .spawn(async move { download::verify_sha256(&path, expected, &counter.cancel) })
            .await?;
    }
    cancelled(counter)?;

    cx.update(|cx| {
        set(|current| {
            current.progress = Progress::Preparing {
                version: version.clone(),
            };
        });
        cx.refresh_windows();
    });
    #[cfg(target_os = "macos")]
    let boot = BootMetadata::AppleLinuxEfi {
        serial_console: false,
    };
    #[cfg(target_os = "linux")]
    let boot = BootMetadata::LinuxKvm {
        profile: super::metadata::KvmProfile::LinuxDesktop,
        serial_console: false,
        tpm: false,
        secure_boot: false,
        agent_transport: super::metadata::AgentTransport::VirtioSerial,
    };
    let identity = new_identity_for(&boot);
    let limits = Limits::host_for_guest(super::metadata::GuestOs::Linux);
    let staging = {
        let (name, qcow2_path, counter) = (name.clone(), image.clone(), counter.clone());
        cx.background_executor()
            .spawn(async move {
                let root = store::root()?;
                let request = linux::StageRequest {
                    root: &root,
                    name: &name,
                    entry,
                    qcow2_path: &qcow2_path,
                    identity: &identity,
                    limits: &limits,
                };
                #[cfg(target_os = "macos")]
                {
                    linux::prepare_in(
                        &request,
                        backend::apple::create_efi_variable_store,
                        &counter.cancel,
                    )
                }
                #[cfg(target_os = "linux")]
                {
                    linux::prepare_in(
                        &request,
                        |efi| backend::kvm::create_efi_vars(efi, false),
                        &counter.cancel,
                    )
                }
            })
            .await?
    };
    cancelled(counter)?;

    let name = name.clone();
    cx.background_executor()
        .spawn(async move {
            let root = store::root()?;
            linux::publish_in(staging, &root, &name)?;
            Ok(())
        })
        .await
}

#[cfg(target_os = "linux")]
async fn run_windows(name: &Name, iso_path: PathBuf, cx: &mut AsyncApp) -> Result<()> {
    cx.update(|cx| {
        set(|current| {
            current.progress = Progress::Preparing {
                version: "Windows 11".to_owned(), // i18n: data
            };
        });
        cx.refresh_windows();
    });
    let name = name.clone();
    cx.background_executor()
        .spawn(async move { windows::create(&name, &iso_path).map(|_| ()) })
        .await
}

#[cfg(target_os = "linux")]
async fn run_custom(name: &Name, iso_path: Option<PathBuf>, cx: &mut AsyncApp) -> Result<()> {
    cx.update(|cx| {
        set(|current| {
            current.progress = Progress::Preparing {
                version: "Custom QEMU".to_owned(), // i18n: data
            };
        });
        cx.refresh_windows();
    });
    let name = name.clone();
    cx.background_executor()
        .spawn(async move { custom::create(&name, iso_path).map(|_| ()) })
        .await
}

#[cfg(test)]
mod tests;
