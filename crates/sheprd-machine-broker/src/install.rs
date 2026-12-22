//! The broker's one machine install: shared between the engine, which starts,
//! reports, and stops it, and the worker thread the backend runs it on.

use sheprd_machine_broker_client::protocol::{
    InstallInfo, InstallPhase, MACOS_INSTALL, NewMachineDefaults,
};
use sheprd_machine_host::{
    Name,
    progress::{Counter, Stage},
};
use std::sync::{Mutex, PoisonError, atomic::Ordering};

/// One machine being made, written by its worker and read by status requests.
#[derive(Debug)]
pub struct Install {
    machine: Name,
    image: String,
    defaults: NewMachineDefaults,
    /// Download bytes and the stop flag, as the host installer reads them.
    pub counter: Counter,
    stage: Mutex<Progress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Progress {
    Stage(Stage),
    /// macOS going onto the disk, in percent.
    Installing(u8),
    Done,
    Failed(String),
}

impl Install {
    pub fn new(machine: Name, image: String, defaults: NewMachineDefaults) -> Self {
        Self {
            machine,
            image,
            defaults,
            counter: Counter::default(),
            stage: Mutex::new(Progress::Stage(Stage::Downloading)),
        }
    }

    pub fn machine(&self) -> &Name {
        &self.machine
    }

    pub fn image(&self) -> &str {
        &self.image
    }

    /// Whether it makes a Mac, rather than a machine from a Linux image.
    pub fn is_macos(&self) -> bool {
        self.image == MACOS_INSTALL
    }

    /// What the person wants new machines to start with.
    pub fn defaults(&self) -> &NewMachineDefaults {
        &self.defaults
    }

    /// Called by the worker as the installer moves on.
    pub fn set_stage(&self, stage: Stage) {
        self.advance(Progress::Stage(stage));
    }

    /// Called by the worker as macOS goes onto the disk.
    pub fn set_percent(&self, percent: u8) {
        self.advance(Progress::Installing(percent));
    }

    fn advance(&self, to: Progress) {
        let mut progress = self.lock();
        if matches!(*progress, Progress::Stage(_) | Progress::Installing(_)) {
            *progress = to;
        }
    }

    pub fn cancelled(&self) -> bool {
        self.counter.cancel.load(Ordering::Relaxed)
    }

    /// Called by the worker once the installer returns.
    pub fn finish(&self, result: Result<(), String>) {
        *self.lock() = match result {
            Ok(()) => Progress::Done,
            Err(_) if self.cancelled() => Progress::Failed("Stopped".to_owned()),
            Err(message) => Progress::Failed(message),
        };
    }

    /// Asks the worker to stop; it ends as failed and keeps its download.
    pub fn cancel(&self) {
        self.counter.cancel.store(true, Ordering::Relaxed);
    }

    pub fn finished(&self) -> bool {
        *self.lock() == Progress::Done
    }

    /// Where it is, for clients, or `None` once the machine is made.
    pub fn info(&self) -> Option<InstallInfo> {
        let progress = self.lock();
        let percent = match *progress {
            Progress::Installing(percent) => Some(percent),
            _ => None,
        };
        let phase = match &*progress {
            Progress::Done => return None,
            Progress::Failed(message) => InstallPhase::Failed {
                message: message.clone(),
            },
            Progress::Stage(Stage::Downloading) => InstallPhase::Downloading {
                done_bytes: self.counter.done.load(Ordering::Relaxed),
                total_bytes: self.counter.total.load(Ordering::Relaxed),
            },
            Progress::Stage(Stage::Verifying) => InstallPhase::Verifying,
            Progress::Stage(Stage::Preparing) | Progress::Installing(_) => InstallPhase::Preparing,
        };
        Some(InstallInfo {
            machine: self.machine.as_str().to_owned(),
            image: self.image.clone(),
            phase,
            percent,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn install() -> Install {
        Install::new(
            Name::try_from("ubuntu".to_owned()).expect("name"),
            "ubuntu-wayland".into(),
            NewMachineDefaults::default(),
        )
    }

    #[test]
    fn reports_download_bytes_then_later_stages_then_nothing_once_made() {
        let install = install();
        install.counter.done.store(3, Ordering::Relaxed);
        install.counter.total.store(9, Ordering::Relaxed);
        assert_eq!(
            install.info().map(|info| info.phase),
            Some(InstallPhase::Downloading {
                done_bytes: 3,
                total_bytes: 9
            })
        );
        install.set_stage(Stage::Preparing);
        assert_eq!(
            install.info().map(|info| info.phase),
            Some(InstallPhase::Preparing)
        );
        install.finish(Ok(()));
        assert!(install.finished());
        assert_eq!(install.info(), None);
    }

    #[test]
    fn macos_going_on_reads_as_preparing_with_a_percentage() {
        let install = install();
        install.set_stage(Stage::Preparing);
        assert_eq!(install.info().and_then(|info| info.percent), None);
        install.set_percent(42);
        let info = install.info().expect("info");
        assert_eq!(
            (info.phase, info.percent),
            (InstallPhase::Preparing, Some(42))
        );
        install.finish(Err("disk full".into()));
        install.set_percent(43);
        assert_eq!(install.info().and_then(|info| info.percent), None);
    }

    #[test]
    fn a_stopped_install_reads_as_stopped_not_as_its_error() {
        let install = install();
        install.cancel();
        install.finish(Err("install was cancelled".into()));
        install.set_stage(Stage::Verifying);
        assert_eq!(
            install.info().map(|info| info.phase),
            Some(InstallPhase::Failed {
                message: "Stopped".into()
            })
        );
    }
}
