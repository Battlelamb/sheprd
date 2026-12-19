//! A machine's hardware, as Virtualization.framework configures it.
//!
//! `objc2-virtualization` marks every call `unsafe`, as it does not check the
//! framework's threading rules. Configurations are plain value objects, built
//! and used on the calling thread.
#![allow(unsafe_code)]

use crate::{
    Error, Result,
    protocol::{Boot, Spec},
};
use objc2::{AnyThread as _, rc::Retained};
use objc2_foundation::{NSArray, NSData, NSError, NSString, NSURL};
use objc2_virtualization::{
    VZDiskImageStorageDeviceAttachment, VZEFIBootLoader, VZEFIVariableStore,
    VZFileSerialPortAttachment, VZGenericMachineIdentifier, VZGenericPlatformConfiguration,
    VZMACAddress, VZMacAuxiliaryStorage, VZMacGraphicsDeviceConfiguration,
    VZMacGraphicsDisplayConfiguration, VZMacHardwareModel, VZMacMachineIdentifier,
    VZMacOSBootLoader, VZMacPlatformConfiguration, VZNATNetworkDeviceAttachment,
    VZUSBKeyboardConfiguration, VZUSBMassStorageDeviceConfiguration,
    VZUSBScreenCoordinatePointingDeviceConfiguration, VZVirtioBlockDeviceConfiguration,
    VZVirtioConsoleDeviceSerialPortConfiguration, VZVirtioEntropyDeviceConfiguration,
    VZVirtioGraphicsDeviceConfiguration, VZVirtioGraphicsScanoutConfiguration,
    VZVirtioNetworkDeviceConfiguration, VZVirtioSocketDeviceConfiguration,
    VZVirtualMachineConfiguration,
};
use std::path::Path;

/// A 2x Retina mode for macOS displays, so text stays sharp.
pub(crate) const DISPLAY_PPI: isize = 220;

/// Builds and validates the configuration of the machine `spec` describes.
pub fn build(spec: &Spec) -> Result<Retained<VZVirtualMachineConfiguration>> {
    match &spec.boot {
        Boot::Macos {
            hardware,
            identity,
            auxiliary,
            installer,
        } => build_macos_configuration(spec, hardware, identity, auxiliary, installer.as_deref()),
        Boot::LinuxEfi {
            identity,
            efi_vars,
            seed_iso,
            serial_log,
        } => build_linux_efi_configuration(
            spec,
            identity,
            efi_vars,
            seed_iso.as_deref(),
            serial_log.as_deref(),
        ),
    }
}

fn build_macos_configuration(
    spec: &Spec,
    hardware: &[u8],
    identity: &[u8],
    auxiliary: &Path,
    installer: Option<&Path>,
) -> Result<Retained<VZVirtualMachineConfiguration>> {
    let hardware = NSData::with_bytes(hardware);
    let identity_data = NSData::with_bytes(identity);
    let auxiliary = file_url(auxiliary);
    let disk = file_url(&spec.disk);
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
                isize::try_from(spec.width).unwrap_or(isize::MAX),
                isize::try_from(spec.height).unwrap_or(isize::MAX),
                DISPLAY_PPI,
            );
        let graphics = VZMacGraphicsDeviceConfiguration::new();
        graphics.setDisplays(&NSArray::from_retained_slice(&[display]));

        let network = build_network(&spec.mac_address)?;

        let configuration = VZVirtualMachineConfiguration::new();
        let boot = VZMacOSBootLoader::new();
        configuration.setBootLoader(Some(&boot));
        configuration.setCPUCount(spec.cpus.into());
        configuration.setMemorySize(u64::from(spec.memory_gib) << 30);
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
    spec: &Spec,
    identity: &[u8],
    efi_vars: &Path,
    seed_iso: Option<&Path>,
    serial_log: Option<&Path>,
) -> Result<Retained<VZVirtualMachineConfiguration>> {
    let identity_data = NSData::with_bytes(identity);
    let efi_url = file_url(efi_vars);
    let disk = file_url(&spec.disk);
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
            isize::try_from(spec.width).unwrap_or(isize::MAX),
            isize::try_from(spec.height).unwrap_or(isize::MAX),
        );
        let graphics = VZVirtioGraphicsDeviceConfiguration::new();
        graphics.setScanouts(&NSArray::from_retained_slice(&[scanout]));

        let network = build_network(&spec.mac_address)?;

        let configuration = VZVirtualMachineConfiguration::new();
        configuration.setBootLoader(Some(&boot));
        configuration.setCPUCount(spec.cpus.into());
        configuration.setMemorySize(u64::from(spec.memory_gib) << 30);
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
unsafe fn build_network(address: &str) -> Result<Retained<VZVirtioNetworkDeviceConfiguration>> {
    // SAFETY: plain configuration objects created and configured on this thread.
    unsafe {
        let network = VZVirtioNetworkDeviceConfiguration::new();
        let address = NSString::from_str(address);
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
