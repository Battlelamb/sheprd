//! Making a Mac: the broker downloads macOS and lays out the machine's files,
//! and `sheprd-vm` finds and installs it, as only a program with the
//! virtualization entitlement can.

use super::{MacosRuntime, build_spec, ensure_service_installed, install_service, vm_service};
use crate::{Error, install::Install};
use sheprd_machine_host::{
    configuration::Bundle,
    install::{apple, download, downloads, finish, forget_other_downloads, lock_macos, prepare},
    progress::Stage,
    store::AUXILIARY,
};
use sheprd_vm::protocol::{Reply, Request};
use std::{
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_secs(1);
const ANSWER: Duration = Duration::from_secs(30);
/// A little over what the service gives Apple.
const LATEST: Duration = Duration::from_secs(75);
/// How long a stopped install gets to let go of its files.
const STOPPING: Duration = Duration::from_secs(60);
/// A service that was just replaced may drop the first request.
const HELLO_TRIES: u32 = 3;

/// Why no Mac was made, in words for the person who asked for one.
#[derive(Debug, thiserror::Error)]
pub(in crate::backend) enum Failure {
    #[error(
        "Every slot is in use. Stop or suspend a machine, then try again. The download is kept"
    )]
    Full,
    #[error(transparent)]
    Host(#[from] sheprd_machine_host::Error),
    #[error("This copy of Sheprd VM cannot install macOS. Reinstall the app")]
    NoInstaller,
    #[error(
        "The running machines belong to an older version. Stop or suspend them, then try again"
    )]
    OldService,
    #[error("{0}")]
    Service(String),
    #[error("Stopped")]
    Stopped,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        match error {
            Error::Host(error) => Self::Host(error),
            // The service's own words, without the broker's before them.
            Error::AgentRefused { message } => Self::Service(message),
            error => Self::Service(error.to_string()),
        }
    }
}

impl From<sheprd_machine_host::install::Error> for Failure {
    fn from(error: sheprd_machine_host::install::Error) -> Self {
        Self::Host(error.into())
    }
}

impl MacosRuntime {
    /// Makes `install`'s machine, on the calling thread. `free` says whether
    /// a slot is. Returns the fewest processors and GB of memory it needs.
    pub(in crate::backend) fn install_macos(
        &self,
        install: &Install,
        free: impl Fn() -> bool,
    ) -> Result<(u16, u16), Failure> {
        // First, as finding out after the download would waste an hour.
        self.ready_to_install()?;
        let Reply::Macos { release } = self.ask(Request::LatestMacos, LATEST)? else {
            return Err(Failure::NoInstaller);
        };
        going(install)?;
        let _lock = lock_macos()?;
        let image = downloads()?.join(format!("{}.ipsw", release.build));
        forget_other_downloads(&image);
        download::fetch(
            &download::agent(),
            &release.url,
            &image,
            download::INSTALL_ROOM,
            &install.counter,
        )?;
        going(install)?;
        install.set_stage(Stage::Preparing);
        let staging = prepare(install.machine(), &release)?;
        // A bundle is read only with its firmware storage in place.
        apple::create_auxiliary(&staging.path().join(AUXILIARY), &release.hardware)?;
        let bundle = Bundle::read_in(staging.path(), false)?;
        let spec = build_spec(install.machine(), &bundle)?;
        going(install)?;
        if !free() {
            return Err(Failure::Full);
        }
        let request = Request::Install {
            spec,
            image: image.clone(),
        };
        self.ask(request, ANSWER)?;
        if let Err(error) = self.follow(install) {
            // Whatever went wrong, its files go now, so nothing may write them.
            let name = install.machine().as_str().to_owned();
            let _ = self.ask(Request::CancelInstall { name }, ANSWER);
            return Err(error);
        }
        finish(staging, install.machine(), &image)?;
        let memory = release.min_memory_bytes.div_ceil(1 << 30);
        Ok((release.min_cpus, u16::try_from(memory).unwrap_or(u16::MAX)))
    }

    /// Reports how far the service has come, until macOS is on the disk.
    fn follow(&self, install: &Install) -> Result<(), Failure> {
        let name = install.machine().as_str().to_owned();
        let mut stopping: Option<Instant> = None;
        loop {
            if install.cancelled() && stopping.is_none() {
                stopping = Some(Instant::now());
                // It may have ended meanwhile, which the next look tells.
                let _ = self.ask(Request::CancelInstall { name: name.clone() }, ANSWER);
            }
            match self.ask(Request::InstallProgress { name: name.clone() }, ANSWER)? {
                Reply::Installing { percent } => install.set_percent(percent),
                // One that was done before it could be stopped is a machine.
                _ => return Ok(()),
            }
            if stopping.is_some_and(|since| since.elapsed() > STOPPING) {
                return Err(Failure::Stopped);
            }
            thread::sleep(POLL);
        }
    }

    /// Has a service run that can install macOS. An older one is replaced,
    /// unless it has machines.
    fn ready_to_install(&self) -> Result<(), Failure> {
        ensure_service_installed()?;
        let (installs, busy) = self.hello()?;
        if installs {
            return Ok(());
        }
        if busy {
            return Err(Failure::OldService);
        }
        let service = vm_service()?;
        service
            .stop()
            .map_err(|error| Failure::Service(error.to_string()))?;
        install_service(&service)?;
        match self.hello()? {
            (true, _) => Ok(()),
            (false, _) => Err(Failure::NoInstaller),
        }
    }

    /// Whether the service installs macOS, and whether it has machines.
    fn hello(&self) -> Result<(bool, bool), Failure> {
        let mut tries = 0;
        loop {
            tries += 1;
            match self.ask(Request::Hello, ANSWER) {
                Ok(Reply::Hello {
                    installs, machines, ..
                }) => return Ok((installs, !machines.is_empty())),
                Ok(_) => return Err(Failure::NoInstaller),
                Err(error) if tries == HELLO_TRIES => return Err(error),
                Err(_) => thread::sleep(POLL),
            }
        }
    }

    fn ask(&self, request: Request, timeout: Duration) -> Result<Reply, Failure> {
        Ok(self.xpc_request(request, timeout)?.0)
    }
}

fn going(install: &Install) -> Result<(), Failure> {
    if install.cancelled() {
        return Err(Failure::Stopped);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_says_what_the_service_said_and_no_more() {
        let refused = Error::AgentRefused {
            message: "macOS did not install: no".to_owned(),
        };
        assert_eq!(
            Failure::from(refused).to_string(),
            "macOS did not install: no"
        );
        let host = Error::Host(sheprd_machine_host::install::Error::NotSupported.into());
        assert_eq!(
            Failure::from(host).to_string(),
            "This Mac cannot run the macOS Apple offers"
        );
    }
}
