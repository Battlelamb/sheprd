//! macOS being put onto new machines. Each belongs to the app that asked for
//! it, whose files it writes, so it ends when that app goes away.

use super::{ASKED, LEAVING, exit_when_idle, find, reply};
use crate::{
    configuration,
    install::{self, Failure, Installing},
    protocol::{Reply, Spec},
    xpc::{self, Message},
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(250);
/// How long Apple gets to say which macOS it offers.
const LATEST: Duration = Duration::from_secs(60);

struct Install {
    /// The app that asked for it, until that goes away.
    app: Option<u64>,
    installing: Installing,
    /// How it ended, until its app hears of it.
    ended: Option<Result<(), Failure>>,
}

thread_local! {
    static INSTALLS: RefCell<BTreeMap<String, Install>> = RefCell::default();
}

pub(super) fn none() -> bool {
    INSTALLS.with_borrow(BTreeMap::is_empty)
}

pub(super) fn has(name: &str) -> bool {
    INSTALLS.with_borrow(|installs| installs.contains_key(name))
}

/// Answers `message` with what Apple offers this Mac.
pub(super) fn latest(message: Message) {
    let slot = install::latest();
    wait(slot, Instant::now(), message);
}

fn wait(slot: install::Slot<Result<install::Release, Failure>>, since: Instant, message: Message) {
    // An idle service would exit with the question open.
    ASKED.set(Some(Instant::now()));
    let answer = match install::take(&slot) {
        Some(Ok(release)) => Reply::Macos { release },
        Some(Err(failure)) => refused(&failure),
        None if since.elapsed() > LATEST => Reply::Refused {
            message:
                "Apple did not say which macOS this Mac can run. Check the internet connection"
                    .to_owned(),
        },
        None => return xpc::after(POLL, move || wait(slot, since, message)),
    };
    reply(&message, &answer);
}

/// Starts putting the macOS in `image` onto the machine `spec` describes, for
/// app `app`.
pub(super) fn begin(app: u64, spec: &Spec, image: &Path) -> Result<(), String> {
    if LEAVING.get() {
        return Err("The virtual machine service is stopping".to_owned());
    }
    if has(&spec.name) || find(&spec.name).is_some() {
        return Err("A machine of that name is running or being installed".to_owned());
    }
    let installing = configuration::build(spec)
        .and_then(|configuration| Installing::start(&configuration, image))
        .map_err(|error| error.to_string())?;
    tracing::info!(name = spec.name, "Installing macOS");
    INSTALLS.with_borrow_mut(|installs| {
        installs.insert(
            spec.name.clone(),
            Install {
                app: Some(app),
                installing,
                ended: None,
            },
        )
    });
    watch(spec.name.clone());
    Ok(())
}

/// Notes the end of `name`'s install, and drops it if nobody is to hear.
fn watch(name: String) {
    let over = INSTALLS.with_borrow_mut(|installs| {
        let Some(install) = installs.get_mut(&name) else {
            return true;
        };
        if let Some(result) = install::take(&install.installing.done) {
            tracing::info!(name, ?result, "macOS install ended");
            install.ended = Some(result);
        }
        install.ended.is_some()
    });
    if !over {
        return xpc::after(POLL, move || watch(name));
    }
    let unheard = |install: &Install| install.app.is_none() || LEAVING.get();
    if INSTALLS.with_borrow(|installs| installs.get(&name).is_some_and(unheard)) {
        remove(&name);
    }
}

fn remove(name: &str) {
    // Dropped after the map is let go of, as that ends the machine.
    let _install = INSTALLS.with_borrow_mut(|installs| installs.remove(name));
    exit_when_idle();
}

/// How `name`'s install goes. Its end is told once.
pub(super) fn progress(name: &str) -> Reply {
    let answer = INSTALLS.with_borrow(|installs| {
        let install = installs.get(name)?;
        Some(match &install.ended {
            None => Reply::Installing {
                percent: percent(install.installing.fraction()),
            },
            Some(Ok(())) => Reply::Done,
            Some(Err(failure)) => refused(failure),
        })
    });
    match answer {
        Some(answer) => {
            if !matches!(answer, Reply::Installing { .. }) {
                remove(name);
            }
            answer
        }
        None => Reply::Refused {
            message: "The macOS install was interrupted".to_owned(),
        },
    }
}

pub(super) fn cancel(name: &str) -> Result<(), String> {
    INSTALLS.with_borrow(|installs| match installs.get(name) {
        Some(install) => {
            install.installing.cancel();
            Ok(())
        }
        None => Err("Nothing is being installed on this machine".to_owned()),
    })
}

/// Stops every install, as the service ends.
pub(super) fn cancel_all() {
    let _ended = INSTALLS.with_borrow_mut(|installs| {
        for install in installs.values() {
            install.installing.cancel();
        }
        installs
            .extract_if(.., |_, install| install.ended.is_some())
            .collect::<Vec<_>>()
    });
}

/// Stops what app `app` was installing, now that it is gone.
pub(super) fn forget(app: u64) {
    let ended: Vec<String> = INSTALLS.with_borrow_mut(|installs| {
        installs
            .iter_mut()
            .filter(|(_, install)| install.app == Some(app))
            .filter_map(|(name, install)| {
                install.app = None;
                install.installing.cancel();
                install.ended.is_some().then(|| name.clone())
            })
            .collect()
    });
    // The others are dropped by their watch, once they have stopped.
    for name in ended {
        remove(&name);
    }
}

fn refused(failure: &Failure) -> Reply {
    Reply::Refused {
        message: failure.to_string(),
    }
}

/// `fraction` in whole percent. It never says all: that is for the end.
fn percent(fraction: f64) -> u8 {
    // The clamp keeps it within `u8`.
    (fraction * 100.).clamp(0., 99.) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_reads_as_all_of_it() {
        assert_eq!(percent(0.), 0);
        assert_eq!(percent(0.429), 42);
        assert_eq!(percent(1.), 99);
    }

    #[test]
    fn an_install_the_service_does_not_have_was_interrupted() {
        assert!(none());
        assert!(!has("mac"));
        assert!(matches!(progress("mac"), Reply::Refused { .. }));
        assert!(cancel("mac").is_err());
    }
}
