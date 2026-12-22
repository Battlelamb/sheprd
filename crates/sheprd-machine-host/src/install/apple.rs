//! What Virtualization does to make a machine: lay out its firmware storage
//! here, and find and install macOS with [`sheprd_vm::install`].
#![allow(unsafe_code)]

use super::Error;
use crate::backend::apple::{description, file_url};
use objc2::AnyThread as _;
use objc2_foundation::NSData;
use objc2_virtualization::{
    VZMacAuxiliaryStorage, VZMacAuxiliaryStorageInitializationOptions, VZMacHardwareModel,
};
pub use sheprd_vm::install::{Failure, Installing, Release, Slot, latest, take};
use std::path::Path;

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Fetch(message) => Self::Fetch(message),
            Failure::Install(message) => Self::Install(message),
            Failure::NotSupported => Self::NotSupported,
        }
    }
}

/// Lays out the firmware storage of a machine of hardware model `hardware`
/// at `path`.
pub fn create_auxiliary(path: &Path, hardware: &[u8]) -> crate::Result<()> {
    let hardware = NSData::with_bytes(hardware);
    // SAFETY: a value object and a new file, made and used on this thread.
    unsafe {
        let model =
            VZMacHardwareModel::initWithDataRepresentation(VZMacHardwareModel::alloc(), &hardware)
                .filter(|model| model.isSupported())
                .ok_or(crate::Error::Hardware)?;
        VZMacAuxiliaryStorage::initCreatingStorageAtURL_hardwareModel_options_error(
            VZMacAuxiliaryStorage::alloc(),
            &file_url(path),
            &model,
            VZMacAuxiliaryStorageInitializationOptions::AllowOverwrite,
        )
        .map_err(|error| crate::Error::Framework(description(&error)))?;
    }
    Ok(())
}
