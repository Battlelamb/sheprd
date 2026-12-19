//! Virtualization.framework configuration for macOS and Linux ARM64 guests.
//!
//! `objc2-virtualization` marks every call `unsafe`, as it does not check
//! the framework's threading rules. Configuration objects are plain
//! value/builder objects constructed on the calling thread; live machines
//! and their views stay with the app that runs them.
#![allow(unsafe_code)]

use crate::{
    Display, Error, Result,
    configuration::{
        BootFiles, Bundle, FIT_HEIGHT, FIT_WIDTH, LINUX_DEFAULT_HEIGHT, LINUX_DEFAULT_WIDTH,
        mac_address,
    },
    metadata::BootMetadata,
};
use objc2::{AnyThread as _, rc::Retained};
use objc2_foundation::{NSArray, NSData, NSError, NSString, NSURL};
use objc2_virtualization::{
    VZDiskImageStorageDeviceAttachment, VZEFIBootLoader, VZEFIVariableStore,
    VZEFIVariableStoreInitializationOptions, VZFileSerialPortAttachment,
    VZGenericMachineIdentifier, VZGenericPlatformConfiguration, VZMACAddress,
    VZMacAuxiliaryStorage, VZMacGraphicsDeviceConfiguration, VZMacGraphicsDisplayConfiguration,
    VZMacHardwareModel, VZMacMachineIdentifier, VZMacOSBootLoader, VZMacPlatformConfiguration,
    VZNATNetworkDeviceAttachment, VZUSBKeyboardConfiguration, VZUSBMassStorageDeviceConfiguration,
    VZUSBScreenCoordinatePointingDeviceConfiguration, VZVirtioBlockDeviceConfiguration,
    VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioEntropyDeviceConfiguration,
    VZVirtioGraphicsDeviceConfiguration, VZVirtioGraphicsScanoutConfiguration,
    VZVirtioNetworkDeviceConfiguration, VZVirtioSocketDeviceConfiguration,
    VZVirtualMachineConfiguration,
};
use std::path::Path;

/// A 2x Retina mode for macOS displays, so text stays sharp.
const DISPLAY_PPI: isize = 220;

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

/// Builds and validates a `VZVirtualMachineConfiguration` for `bundle`.
pub fn build_configuration(bundle: &Bundle) -> Result<Retained<VZVirtualMachineConfiguration>> {
    match &bundle.boot {
        BootFiles::Macos {
            hardware,
            identity,
            auxiliary,
            installer,
        } => build_macos_configuration(bundle, hardware, identity, auxiliary, installer.as_deref()),
        BootFiles::LinuxEfi {
            identity,
            efi_vars,
            seed_iso,
            serial_log,
        } => build_linux_efi_configuration(
            bundle,
            identity,
            efi_vars,
            seed_iso.as_deref(),
            serial_log.as_deref(),
        ),
        BootFiles::Kvm { .. } => Err(Error::Unsupported),
    }
}

fn build_macos_configuration(
    bundle: &Bundle,
    hardware: &[u8],
    identity: &[u8],
    auxiliary: &Path,
    installer: Option<&Path>,
) -> Result<Retained<VZVirtualMachineConfiguration>> {
    let hardware = NSData::with_bytes(hardware);
    let identity_data = NSData::with_bytes(identity);
    let auxiliary = file_url(auxiliary);
    let disk = file_url(&bundle.disk);
    let (width, height) = match bundle.settings.display {
        Display::Fit => (FIT_WIDTH, FIT_HEIGHT),
        Display::Fixed { width, height } => (width, height),
    };
    // SAFETY: plain configuration objects, built and used on this thread.
    // Each init is given the object its class requires.
    unsafe {
        let hardware =
            VZMacHardwareModel::initWithDataRepresentation(VZMacHardwareModel::alloc(), &hardware)
                .filter(|model| model.isSupported())
                .ok_or(Error::Hardware)?;
        let machine_id = VZMacMachineIdentifier::initWithDataRepresentation(
            VZMacMachineIdentifier::alloc(),
            &identity_data,
        )
        .ok_or(Error::Hardware)?;
        let platform = VZMacPlatformConfiguration::new();
        platform.setHardwareModel(&hardware);
        platform.setMachineIdentifier(&machine_id);
        let auxiliary =
            VZMacAuxiliaryStorage::initWithURL(VZMacAuxiliaryStorage::alloc(), &auxiliary);
        platform.setAuxiliaryStorage(Some(&auxiliary));

        let attachment = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &disk,
            false,
        )
        .map_err(|error| Error::Framework(description(&error)))?;
        let block = VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &attachment,
        );

        let display =
            VZMacGraphicsDisplayConfiguration::initWithWidthInPixels_heightInPixels_pixelsPerInch(
                VZMacGraphicsDisplayConfiguration::alloc(),
                isize::try_from(width).unwrap_or(isize::MAX),
                isize::try_from(height).unwrap_or(isize::MAX),
                DISPLAY_PPI,
            );
        let graphics = VZMacGraphicsDeviceConfiguration::new();
        graphics.setDisplays(&NSArray::from_retained_slice(&[display]));

        let network = build_network(identity)?;

        let configuration = VZVirtualMachineConfiguration::new();
        let boot = VZMacOSBootLoader::new();
        configuration.setBootLoader(Some(&boot));
        configuration.setCPUCount(bundle.settings.cpus.into());
        configuration.setMemorySize(u64::from(bundle.settings.memory_gib) << 30);
        configuration.setPlatform(&platform);

        let mut storage = vec![Retained::into_super(block)];
        if let Some(installer) = installer {
            // A USB disk, so the guest shows it on the desktop as one plugged
            // in. Read-only: nothing in the guest changes it.
            let attachment = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                VZDiskImageStorageDeviceAttachment::alloc(),
                &file_url(installer),
                true,
            )
            .map_err(|error| Error::Framework(description(&error)))?;
            storage.push(Retained::into_super(
                VZUSBMassStorageDeviceConfiguration::initWithAttachment(
                    VZUSBMassStorageDeviceConfiguration::alloc(),
                    &attachment,
                ),
            ));
        }
        configuration.setStorageDevices(&NSArray::from_retained_slice(&storage));
        configuration.setGraphicsDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            graphics,
        )]));
        attach_common_devices(&configuration, network);
        configuration
            .validateWithError()
            .map_err(|error| Error::Framework(description(&error)))?;
        configuration
            .validateSaveRestoreSupportWithError()
            .map_err(|error| Error::Framework(description(&error)))?;
        Ok(configuration)
    }
}

fn build_linux_efi_configuration(
    bundle: &Bundle,
    identity: &[u8],
    efi_vars: &Path,
    seed_iso: Option<&Path>,
    serial_log: Option<&Path>,
) -> Result<Retained<VZVirtualMachineConfiguration>> {
    let identity_data = NSData::with_bytes(identity);
    let efi_url = file_url(efi_vars);
    let disk = file_url(&bundle.disk);
    let (width, height) = match bundle.settings.display {
        Display::Fit => (LINUX_DEFAULT_WIDTH, LINUX_DEFAULT_HEIGHT),
        Display::Fixed { width, height } => (width, height),
    };
    // SAFETY: plain configuration objects, built and used on this thread.
    unsafe {
        let machine_id = VZGenericMachineIdentifier::initWithDataRepresentation(
            VZGenericMachineIdentifier::alloc(),
            &identity_data,
        )
        .ok_or(Error::Hardware)?;
        let platform = VZGenericPlatformConfiguration::new();
        platform.setMachineIdentifier(&machine_id);

        let variable_store = VZEFIVariableStore::initWithURL(VZEFIVariableStore::alloc(), &efi_url);
        let boot = VZEFIBootLoader::new();
        boot.setVariableStore(Some(&variable_store));

        let attachment = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &disk,
            false,
        )
        .map_err(|error| Error::Framework(description(&error)))?;
        let block = VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &attachment,
        );

        let mut storage = vec![Retained::into_super(block)];
        if let Some(seed_path) = seed_iso {
            let seed_attachment = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
                VZDiskImageStorageDeviceAttachment::alloc(),
                &file_url(seed_path),
                true,
            )
            .map_err(|error| Error::Framework(description(&error)))?;
            storage.push(Retained::into_super(
                VZVirtioBlockDeviceConfiguration::initWithAttachment(
                    VZVirtioBlockDeviceConfiguration::alloc(),
                    &seed_attachment,
                ),
            ));
        }

        let scanout = VZVirtioGraphicsScanoutConfiguration::initWithWidthInPixels_heightInPixels(
            VZVirtioGraphicsScanoutConfiguration::alloc(),
            isize::try_from(width).unwrap_or(isize::MAX),
            isize::try_from(height).unwrap_or(isize::MAX),
        );
        let graphics = VZVirtioGraphicsDeviceConfiguration::new();
        graphics.setScanouts(&NSArray::from_retained_slice(&[scanout]));

        let network = build_network(identity)?;

        let configuration = VZVirtualMachineConfiguration::new();
        configuration.setBootLoader(Some(&boot));
        configuration.setCPUCount(bundle.settings.cpus.into());
        configuration.setMemorySize(u64::from(bundle.settings.memory_gib) << 30);
        configuration.setPlatform(&platform);
        configuration.setStorageDevices(&NSArray::from_retained_slice(&storage));
        configuration.setGraphicsDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            graphics,
        )]));
        if let Some(serial_path) = serial_log {
            let attachment = VZFileSerialPortAttachment::initWithURL_append_error(
                VZFileSerialPortAttachment::alloc(),
                &file_url(serial_path),
                true,
            )
            .map_err(|error| Error::Framework(description(&error)))?;
            let serial = VZVirtioConsoleDeviceSerialPortConfiguration::new();
            serial.setAttachment(Some(&attachment));
            configuration.setSerialPorts(&NSArray::from_retained_slice(&[Retained::into_super(
                serial,
            )]));
        }
        attach_common_devices(&configuration, network);
        configuration
            .validateWithError()
            .map_err(|error| Error::Framework(description(&error)))?;
        Ok(configuration)
    }
}

/// # Safety
/// Must be called on the configuration-building thread with valid objects.
unsafe fn build_network(identity: &[u8]) -> Result<Retained<VZVirtioNetworkDeviceConfiguration>> {
    // SAFETY: plain configuration objects created and configured on this thread.
    unsafe {
        let network = VZVirtioNetworkDeviceConfiguration::new();
        let address = NSString::from_str(&mac_address(identity));
        let address =
            VZMACAddress::initWithString(VZMACAddress::alloc(), &address).ok_or(Error::Hardware)?;
        network.setMACAddress(&address);
        let nat = VZNATNetworkDeviceAttachment::new();
        network.setAttachment(Some(&nat));
        Ok(network)
    }
}

/// # Safety
/// Must be called on the configuration-building thread with valid objects.
unsafe fn attach_common_devices(
    configuration: &VZVirtualMachineConfiguration,
    network: Retained<VZVirtioNetworkDeviceConfiguration>,
) {
    // SAFETY: plain configuration objects created and attached on this thread.
    unsafe {
        configuration.setKeyboards(&NSArray::from_retained_slice(&[Retained::into_super(
            VZUSBKeyboardConfiguration::new(),
        )]));
        configuration.setPointingDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZUSBScreenCoordinatePointingDeviceConfiguration::new(),
        )]));
        configuration.setEntropyDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioEntropyDeviceConfiguration::new(),
        )]));
        configuration.setNetworkDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            network,
        )]));
        // Sheprd Agent answers on this, with no network between.
        configuration.setSocketDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioSocketDeviceConfiguration::new(),
        )]));
    }
}

pub fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

pub fn description(error: &NSError) -> String {
    error.localizedDescription().to_string()
}
