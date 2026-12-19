//! Apple Virtualization.framework guests, which run in a service of their own
//! (`sheprd-vm`) and go on while the app quits, restarts, or updates.
//!
//! This is the app's side: [`link`] talks to the service, [`view`] shows a
//! machine's screen, and [`AppleVm`] is a machine the service has. Making a
//! machine's files and installing macOS still happen in the app.
#![allow(unsafe_code)]

mod link;
mod view;

pub(in crate::machine) use link::{adopt, send};
pub(crate) use sheprd_vm::configuration::{description, file_url};
pub(crate) use view::MachineView;

use crate::machine::{
    Display, Error, Name, Result, agent,
    configuration::{
        BootFiles, Bundle, FIT_HEIGHT, FIT_WIDTH, LINUX_DEFAULT_HEIGHT, LINUX_DEFAULT_WIDTH,
        mac_address,
    },
    metadata::BootMetadata,
    store,
};
use gpui::{App, AsyncApp, Task};
use objc2::{AnyThread as _, rc::Retained};
use objc2_virtualization::{
    VZEFIVariableStore, VZEFIVariableStoreInitializationOptions, VZGenericMachineIdentifier,
    VZMacMachineIdentifier,
};
use sheprd_vm::protocol::{Boot, Request, Spec};
use std::{os::fd::OwnedFd, path::Path};

/// A machine's display, which takes a page's place in a tab.
pub(crate) type View = Retained<MachineView>;

/// One machine the service has, by name.
#[derive(Clone)]
pub(crate) struct AppleVm(Name);

impl AppleVm {
    pub(crate) fn new(name: Name) -> Self {
        Self(name)
    }

    fn name(&self) -> String {
        self.0.as_str().to_owned()
    }

    /// Has the service start it as `spec` says. `done` hears what went wrong.
    pub(crate) fn start(
        &self,
        spec: Spec,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        link::tell(&Request::Start { spec }, app, done);
    }

    /// Has the service save and stop it.
    pub(crate) fn suspend(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        link::tell(&Request::Suspend { name: self.name() }, app, done);
    }

    pub(crate) fn stop(
        &self,
        app: AsyncApp,
        done: impl FnOnce(Option<String>, &mut App) + 'static,
    ) {
        link::tell(&Request::Stop { name: self.name() }, app, done);
    }

    /// Asks the guest to shut down. It may take its time, so a refusal is
    /// only logged.
    pub(crate) fn request_stop(&self, app: AsyncApp) {
        let name = self.0.clone();
        link::tell(
            &Request::ShutDown { name: self.name() },
            app,
            move |refusal, _| {
                if let Some(message) = refusal {
                    tracing::warn!(%name, %message, "Cannot shut a machine down");
                }
            },
        );
    }

    /// Opens a host-to-guest vsock stream on `port`.
    pub(crate) fn connect_vsock(&self, port: u32, cx: &mut App) -> Task<agent::Result<OwnedFd>> {
        let name = self.0.clone();
        let request = Request::Connect {
            name: self.name(),
            port,
        };
        cx.spawn(async move |cx: &mut AsyncApp| {
            let answer = link::ask(&request, agent::CONNECT, cx).await;
            let reason = match answer {
                Ok((_, Some(socket))) => return Ok(socket),
                Ok((_, None)) => "no socket".to_owned(), // i18n: data
                Err(error) => error.to_string(),
            };
            Err(agent::Error::Unreachable { name, reason })
        })
    }
}

/// What the service needs to start machine `name` from `bundle`.
pub(crate) fn spec(name: &Name, bundle: &Bundle) -> Result<Spec> {
    let capabilities = bundle.capabilities();
    let macos = matches!(bundle.boot, BootFiles::Macos { .. });
    let (width, height) = match bundle.settings.display {
        Display::Fixed { width, height } => (width, height),
        Display::Fit if macos => (FIT_WIDTH, FIT_HEIGHT),
        Display::Fit => (LINUX_DEFAULT_WIDTH, LINUX_DEFAULT_HEIGHT),
    };
    let (identity, boot) = match &bundle.boot {
        BootFiles::Macos {
            hardware,
            identity,
            auxiliary,
            installer,
        } => (
            identity,
            Boot::Macos {
                hardware: hardware.clone(),
                identity: identity.clone(),
                auxiliary: auxiliary.clone(),
                installer: installer.clone(),
            },
        ),
        BootFiles::LinuxEfi {
            identity,
            efi_vars,
            seed_iso,
            serial_log,
        } => (
            identity,
            Boot::LinuxEfi {
                identity: identity.clone(),
                efi_vars: efi_vars.clone(),
                seed_iso: seed_iso.clone(),
                serial_log: serial_log.clone(),
            },
        ),
        BootFiles::Kvm { .. } => return Err(Error::Unsupported),
    };
    Ok(Spec {
        name: name.as_str().to_owned(),
        cpus: bundle.settings.cpus,
        memory_gib: bundle.settings.memory_gib,
        width,
        height,
        fit: bundle.settings.display == Display::Fit && capabilities.dynamic_display,
        disk: bundle.disk.clone(),
        mac_address: mac_address(identity),
        boot,
        state_file: capabilities
            .save_restore
            .then(|| bundle.disk.with_file_name(store::STATE)),
        resume: bundle.saved.is_some(),
    })
}

/// Generates a fresh machine identifier appropriate for `boot`.
pub(crate) fn new_identity(boot: &BootMetadata) -> Vec<u8> {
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
pub(crate) fn create_efi_variable_store(path: &Path) -> Result<()> {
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
