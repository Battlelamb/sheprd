//! The broker's one machine install: shared between the engine, which starts,
//! reports, and stops it, and the worker thread the backend runs it on.

use sheprd_machine_broker_client::protocol::{InstallInfo, InstallPhase};
use sheprd_machine_host::{
    Name,
    install::{download::Counter, linux::Stage},
};
use std::sync::{Mutex, PoisonError, atomic::Ordering};

/// One machine being made, written by its worker and read by status requests.
#[derive(Debug)]
pub struct Install {
    machine: Name,
    image: String,
    /// Download bytes and the stop flag, as the host installer reads them.
    pub counter: Counter,
    stage: Mutex<Progress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Progress {
    Stage(Stage),
    Done,
    Failed(String),
}

impl Install {
    pub fn new(machine: Name, image: String) -> Self {
        Self {
            machine,
            image,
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

    /// Called by the worker as the installer moves on.
    pub fn set_stage(&self, stage: Stage) {
        let mut progress = self.lock();
        if matches!(*progress, Progress::Stage(_)) {
            *progress = Progress::Stage(stage);
        }
    }

    /// Called by the worker once the installer returns.
    pub fn finish(&self, result: Result<(), String>) {
        *self.lock() = match result {
            Ok(()) => Progress::Done,
            Err(_) if self.counter.cancel.load(Ordering::Relaxed) => {
                Progress::Failed("Stopped".to_owned())
            }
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
        let phase = match &*self.lock() {
            Progress::Done => return None,
            Progress::Failed(message) => InstallPhase::Failed {
                message: message.clone(),
            },
            Progress::Stage(Stage::Downloading) => InstallPhase::Downloading {
                done_bytes: self.counter.done.load(Ordering::Relaxed),
                total_bytes: self.counter.total.load(Ordering::Relaxed),
            },
            Progress::Stage(Stage::Verifying) => InstallPhase::Verifying,
            Progress::Stage(Stage::Preparing) => InstallPhase::Preparing,
        };
        Some(InstallInfo {
            machine: self.machine.as_str().to_owned(),
            image: self.image.clone(),
            phase,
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
