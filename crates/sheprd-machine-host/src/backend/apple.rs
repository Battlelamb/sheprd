//! Virtualization.framework helpers for a machine's files: its identity and
//! its EFI variable store. Building a running machine's configuration is in
//! [`sheprd_vm::configuration`], with the service that runs it.
//!
//! `objc2-virtualization` marks every call `unsafe`, as it does not check
//! the framework's threading rules. These are plain value objects made and
//! read on the calling thread.
#![allow(unsafe_code)]

use crate::{Error, Result, metadata::BootMetadata};
use objc2::AnyThread as _;
use objc2_virtualization::{
    VZEFIVariableStore, VZEFIVariableStoreInitializationOptions, VZGenericMachineIdentifier,
    VZMacMachineIdentifier,
};
pub use sheprd_vm::configuration::{description, file_url};
use std::path::Path;

/// Generates a fresh machine identifier appropriate for `boot`.
pub fn new_identity(boot: &BootMetadata) -> Vec<u8> {
    // SAFETY: plain value objects, made and read on this thread.
    unsafe {
        match boot {
            BootMetadata::AppleMacos => VZMacMachineIdentifier::new().dataRepresentation().to_vec(),
            BootMetadata::AppleLinuxEfi { .. } | BootMetadata::LinuxKvm { .. } => {
                VZGenericMachineIdentifier::new()
                    .dataRepresentation()
                    .to_vec()
            }
        }
    }
}

/// Creates a new EFI variable store file at `path` for an ARM64 Linux EFI VM.
pub fn create_efi_variable_store(path: &Path) -> Result<()> {
    // SAFETY: creates a new EFI variable store value/file on the calling thread.
    unsafe {
        VZEFIVariableStore::initCreatingVariableStoreAtURL_options_error(
            VZEFIVariableStore::alloc(),
            &file_url(path),
            VZEFIVariableStoreInitializationOptions::AllowOverwrite,
        )
        .map_err(|error| Error::Framework(description(&error)))?;
    }
    Ok(())
}
