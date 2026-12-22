//! What Virtualization does to put macOS on a new machine: say which macOS
//! this Mac runs best and where Apple keeps it, and install that onto the
//! machine's disk. Both need the virtualization entitlement, which the app
//! and the service have, and the machine broker does not.
//!
//! The framework answers through completion handlers, some on a thread of
//! its own choosing, so each answer goes into a [`Slot`] the main thread
//! polls.
//!
//! `objc2-virtualization` marks every call `unsafe`, as it does not check the
//! framework's threading rules. The machine and its installer are made and
//! driven on the main thread, the machine's queue.
#![allow(unsafe_code)]

pub use crate::protocol::Release;
use crate::{
    Error,
    configuration::{description, file_url},
};
use block2::RcBlock;
use objc2::{AnyThread as _, MainThreadMarker, rc::Retained};
use objc2_foundation::NSError;
use objc2_virtualization::{
    VZMacOSInstaller, VZMacOSRestoreImage, VZVirtualMachine, VZVirtualMachineConfiguration,
};
use std::{
    path::Path,
    ptr::NonNull,
    sync::{Arc, Mutex, PoisonError},
};

/// Why macOS did not get onto a machine, with what Virtualization said as its
/// message: an `NSError` cannot leave the thread it arrived on.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    #[error("Cannot find macOS for this Mac: {0}")]
    Fetch(String),
    #[error("macOS did not install: {0}")]
    Install(String),
    #[error("This Mac cannot run the macOS Apple offers")]
    NotSupported,
}

/// Where an answer lands, from whichever thread gives it.
pub type Slot<T> = Arc<Mutex<Option<T>>>;

/// Takes what `slot` holds, if anything has landed yet.
pub fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner).take()
}

fn fill<T>(slot: &Slot<T>, value: T) {
    slot.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert(value);
}

/// Asks Apple for the newest macOS this Mac can run.
pub fn latest() -> Slot<Result<Release, Failure>> {
    let slot: Slot<Result<Release, Failure>> = Arc::default();
    let answer = slot.clone();
    let done = RcBlock::new(
        move |image: *mut VZMacOSRestoreImage, error: *mut NSError| {
            // SAFETY: the framework passes null or objects that outlive this call.
            fill(&answer, unsafe { release(image, error) });
        },
    );
    // SAFETY: a class method; the framework copies the block, which only
    // touches the slot, so any thread may call it.
    unsafe { VZMacOSRestoreImage::fetchLatestSupportedWithCompletionHandler(&done) };
    slot
}

/// What the fetched `image` says, or why there is none.
///
/// # Safety
///
/// Each pointer is null or points to an object alive for this call.
unsafe fn release(
    image: *mut VZMacOSRestoreImage,
    error: *mut NSError,
) -> Result<Release, Failure> {
    // SAFETY: as the caller promises.
    if let Some(error) = NonNull::new(error) {
        return Err(Failure::Fetch(description(unsafe { error.as_ref() })));
    }
    // SAFETY: as the caller promises.
    let image = unsafe { NonNull::new(image).ok_or(Failure::NotSupported)?.as_ref() };
    // SAFETY: plain reads of a fetched image's properties.
    unsafe {
        let requirements = image
            .mostFeaturefulSupportedConfiguration()
            .ok_or(Failure::NotSupported)?;
        let hardware = requirements.hardwareModel();
        if !hardware.isSupported() {
            return Err(Failure::NotSupported);
        }
        let url = image
            .URL()
            .absoluteString()
            .map(|url| url.to_string())
            .ok_or(Failure::NotSupported)?;
        let os = image.operatingSystemVersion();
        Ok(Release {
            url,
            build: image.buildVersion().to_string(),
            version: version(os.majorVersion, os.minorVersion, os.patchVersion),
            hardware: hardware.dataRepresentation().to_vec(),
            min_cpus: u16::try_from(requirements.minimumSupportedCPUCount()).unwrap_or(u16::MAX),
            min_memory_bytes: requirements.minimumSupportedMemorySize(),
        })
    }
}

/// A macOS version as Apple writes it, without a zero patch.
pub fn version(major: isize, minor: isize, patch: isize) -> String {
    match patch {
        0 => format!("{major}.{minor}"),         // i18n: data
        _ => format!("{major}.{minor}.{patch}"), // i18n: data
    }
}

/// macOS being installed onto a machine that never shows: the installer
/// boots it, writes its disk, and stops it.
pub struct Installing {
    _machine: Retained<VZVirtualMachine>,
    installer: Retained<VZMacOSInstaller>,
    pub done: Slot<Result<(), Failure>>,
}

impl Installing {
    /// Installs the restore image at `image` with `configuration`.
    pub fn start(
        configuration: &VZVirtualMachineConfiguration,
        image: &Path,
    ) -> crate::Result<Self> {
        MainThreadMarker::new().ok_or(Error::Unsupported)?;
        let done: Slot<Result<(), Failure>> = Arc::default();
        let answer = done.clone();
        let finished = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: the framework passes null or an error that outlives this
            // call.
            let result = match NonNull::new(error) {
                None => Ok(()),
                Some(error) => Err(Failure::Install(description(unsafe { error.as_ref() }))),
            };
            fill(&answer, result);
        });
        // SAFETY: on the main thread, so the machine's queue is the main
        // queue, where the installer must be made and started. The
        // configuration was validated, and the image is a local file.
        unsafe {
            let machine =
                VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), configuration);
            let installer = VZMacOSInstaller::initWithVirtualMachine_restoreImageURL(
                VZMacOSInstaller::alloc(),
                &machine,
                &file_url(image),
            );
            installer.installWithCompletionHandler(&finished);
            Ok(Self {
                _machine: machine,
                installer,
                done,
            })
        }
    }

    /// How far it has come, from 0 to 1.
    pub fn fraction(&self) -> f64 {
        // SAFETY: reads the installer's progress on the main thread.
        let fraction = unsafe { self.installer.progress().fractionCompleted() };
        if fraction.is_finite() {
            fraction.clamp(0., 1.)
        } else {
            0.
        }
    }

    /// Stops it; its completion then reports the cancellation.
    pub fn cancel(&self) {
        // SAFETY: cancelling a started installer's progress is how Apple
        // stops one, on the main thread.
        unsafe { self.installer.progress().cancel() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_read_as_apple_writes_them() {
        assert_eq!(version(26, 1, 0), "26.1");
        assert_eq!(version(15, 6, 1), "15.6.1");
    }
}
