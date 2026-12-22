//! `machine list`, `set`, `suspend`, and `delete`. Deleting asks in Settings:
//! it destroys what is on the machine, so the user confirms there.

use super::*;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::{
    control::{
        protocol::tabs::{MachineImageInfo, MachineInfo, MachineState},
        server::window_for,
    },
    i18n::Localize as _,
    machine::settings_request::Request,
    machine::{self, Limits, Listing, Name, Settings, Status, image},
    window::main_window::MainWindow,
};

#[cfg(any(target_os = "macos", target_os = "linux"))]
use crate::settings_window::MachineDeletion as Asked;

/// What `machine set` changes: CPUs, memory in GB, and the display.
type Changes = (Option<u16>, Option<u16>, Option<String>);

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn unsupported(incoming: socket::Incoming) {
    incoming.respond(Response::error(
        ErrorCode::Unsupported,
        "Virtual machines require Apple silicon macOS or Linux with KVM",
    ));
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn list(incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn set(_: String, _: Changes, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn start(_: &Caller, _: String, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn suspend(_: String, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn delete(_: &Caller, _: String, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn new(
    _: &Caller,
    _: Option<String>,
    _: Option<String>,
    _: Option<sheprd_control_protocol::protocol::tabs::GuestOs>,
    _: Option<String>,
    incoming: socket::Incoming,
    _: &mut App,
) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn image_list(incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn image_save(_: String, _: String, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(super) fn image_delete(_: &Caller, _: String, incoming: socket::Incoming, _: &mut App) {
    unsupported(incoming);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn named(name: String, incoming: socket::Incoming) -> Option<(Name, socket::Incoming)> {
    match Name::try_from(name) {
        Ok(name) => Some((name, incoming)),
        Err(error) => {
            incoming.respond(Response::error(
                ErrorCode::InvalidRequest,
                error.to_string(),
            ));
            None
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn info(listing: Listing, cx: &mut App) -> MachineInfo {
    let capabilities = listing.capabilities();
    let state = match (machine::status(&listing.name), listing.saved) {
        (Status::Running, _) => MachineState::Running,
        (Status::Starting, _) => MachineState::Starting,
        (Status::Saving, _) => MachineState::Saving,
        (Status::Failed(_), _) => MachineState::Failed,
        (Status::Stopped, true) => MachineState::Suspended,
        (Status::Stopped, false) => MachineState::Stopped,
    };
    MachineInfo {
        reservation: machine_claims::describe(listing.name.as_str(), cx),
        name: listing.name.to_string(),
        state,
        os: listing.guest.os,
        arch: listing.guest.arch,
        image: listing.guest.image_label(),
        capabilities,
        cpus: listing.settings.cpus,
        memory_gib: listing.settings.memory_gib,
        display: listing.settings.display.to_string(),
        disk_bytes: listing.disk_bytes,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn failed(error: &machine::Error) -> Response {
    Response::error(ErrorCode::Failed, error.to_string())
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn list(incoming: socket::Incoming, cx: &mut App) {
    let read = cx
        .background_executor()
        .spawn(async { (machine::list(), machine::lend::Survey::read()) });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let (listed, survey) = read.await;
        let response = cx.update(|cx| match listed {
            Ok(listings) => Response::Tab {
                reply: Reply::Machines {
                    capacity: Some(survey.capacity(machine::capacity().in_use)),
                    lending: Some(survey.lending(
                        crate::control::server::relay::lends(cx),
                        machine::capacity().in_use,
                    )),
                    machines: listings
                        .into_iter()
                        .map(|listing| info(listing, cx))
                        .collect(),
                },
            },
            Err(error) => failed(&error),
        });
        incoming.respond(response);
    })
    .detach();
}

/// `settings` with `changes`, checked against this host's limits for `guest_os`.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn changed(
    guest_os: sheprd_control_protocol::protocol::tabs::GuestOs,
    settings: Settings,
    changes: Changes,
) -> machine::Result<Settings> {
    let (cpus, memory_gib, display) = changes;
    let settings = Settings {
        cpus: cpus.unwrap_or(settings.cpus),
        memory_gib: memory_gib.unwrap_or(settings.memory_gib),
        display: display.map_or(Ok(settings.display), |display| display.parse())?,
    };
    Limits::host_for_guest(guest_os).check(&settings)?;
    Ok(settings)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn set(name: String, changes: Changes, incoming: socket::Incoming, cx: &mut App) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    let write = cx.background_executor().spawn(async move {
        machine::update_settings_with_guest(&name, |guest_os, settings| {
            changed(guest_os, settings, changes)
        })?;
        Ok::<_, machine::Error>(name)
    });
    cx.spawn(async move |_: &mut gpui::AsyncApp| {
        incoming.respond(match write.await {
            Ok(name) => Response::done(format!("{name} takes these when it next boots")),
            Err(error @ machine::Error::NotInstalled(_)) => {
                Response::error(ErrorCode::NotFound, error.to_string())
            }
            Err(
                error @ (machine::Error::Cpus { .. }
                | machine::Error::Memory { .. }
                | machine::Error::InvalidDisplay),
            ) => Response::error(ErrorCode::InvalidRequest, error.localize()),
            Err(error) => failed(&error),
        });
    })
    .detach();
}

/// Starts machine `name` without a tab, as a borrowed machine does: no one
/// is at its screen. Answers once it is on its way; `machine agent` tells
/// when it is ready.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn start(caller: &Caller, name: String, incoming: socket::Incoming, cx: &mut App) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    let caller = caller.clone();
    let read = cx
        .background_executor()
        .spawn(async { machine::lend::Survey::read() });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let survey = read.await;
        let response = cx.update(|cx| {
            if let Some(refusal) = machine_claims::not_lending(&caller, survey, cx) {
                return refusal;
            }
            let pane =
                crate::control::origin(caller.pane_id.as_deref(), caller.terminal_id.as_deref())
                    .map(std::borrow::Cow::into_owned);
            match machine::status(&name) {
                Status::Running | Status::Starting => {
                    machine::live::note_pane_use(pane, name.to_string(), None, false, cx);
                    return Response::done(format!("{name} is running")); // i18n: data
                }
                Status::Saving => {
                    return Response::error(
                        ErrorCode::Busy,
                        format!("{name} is saving; start it once it stops"), // i18n: data
                    );
                }
                Status::Stopped | Status::Failed(_) => {}
            }
            let capacity = survey.capacity(machine::capacity().in_use);
            if let Err(error) = machine::check_capacity_in(&name, capacity) {
                return Response::error(ErrorCode::Busy, error.to_string());
            }
            machine::start(&name, cx);
            match machine::status(&name) {
                Status::Failed(reason) => Response::error(ErrorCode::Failed, reason),
                _ => {
                    machine::live::note_pane_use(pane, name.to_string(), None, false, cx);
                    Response::done(format!("Starting {name}")) // i18n: data
                }
            }
        });
        incoming.respond(response);
    })
    .detach();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn suspend(name: String, incoming: socket::Incoming, cx: &mut App) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    if machine::status(&name) != Status::Running {
        return incoming.respond(Response::error(
            ErrorCode::Failed,
            format!("{name} is not running"), // i18n: data
        ));
    }
    match machine::suspend(&name, cx) {
        Ok(()) => incoming.respond(Response::done(format!("Saving {name}"))),
        Err(error @ machine::Error::UnsupportedCapability { .. }) => {
            incoming.respond(Response::error(ErrorCode::Unsupported, error.localize()));
        }
        Err(error) => incoming.respond(failed(&error)),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn delete(caller: &Caller, name: String, incoming: socket::Incoming, cx: &mut App) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    let handle = match window_for(caller, cx) {
        Ok(handle) => handle,
        Err(response) => return incoming.respond(response),
    };
    let read = cx.background_executor().spawn(async { machine::list() });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let found = read
            .await
            .is_ok_and(|listings| listings.iter().any(|listing| listing.name == name));
        if !found {
            return incoming.respond(Response::error(
                ErrorCode::NotFound,
                format!("No virtual machine is called {name}"), // i18n: data
            ));
        }
        incoming.respond(
            cx.update(|cx| offer_settings(handle, Request::Delete(Asked::Machine(name)), cx)),
        );
    })
    .detach();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn offer_settings(handle: MainWindow, request: Request, cx: &mut App) -> Response {
    match handle.update(cx, |view, _, cx| view.offer_machine_request(request, cx)) {
        Ok(true) => {
            Response::done("Added a notice to review the request in Virtual machines settings")
        }
        Ok(false) => Response::error(
            ErrorCode::WindowBusy,
            "Another virtual machine settings request is waiting",
        ),
        Err(_) => closed(),
    }
}

/// Offers to download macOS and create a machine once the user reviews it.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn offer(caller: &Caller, name: Option<String>, incoming: socket::Incoming, cx: &mut App) {
    let (name, incoming) = match name {
        Some(name) => match named(name, incoming) {
            Some((name, incoming)) => (Some(name), incoming),
            None => return,
        },
        None => (None, incoming),
    };
    let handle = match window_for(caller, cx) {
        Ok(handle) => handle,
        Err(response) => return incoming.respond(response),
    };
    let read = cx.background_executor().spawn(async { machine::list() });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let listings = read.await;
        let taken = name.as_ref().is_some_and(|name| {
            listings
                .as_ref()
                .is_ok_and(|listings| listings.iter().any(|listing| listing.name == *name))
        });
        if let Some(name) = name.as_ref().filter(|_| taken) {
            return incoming.respond(refused(&machine::Error::Exists(name.clone())));
        }
        incoming.respond(cx.update(|cx| offer_settings(handle, Request::Create(name), cx)));
    })
    .detach();
}

/// What a failure to make or save a machine says to the caller.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn refused(error: &machine::Error) -> Response {
    let code = match error {
        machine::Error::ImageNotFound(_) | machine::Error::NotInstalled(_) => ErrorCode::NotFound,
        machine::Error::Busy(_) | machine::Error::Suspended(_) => ErrorCode::Busy,
        machine::Error::Exists(_) => ErrorCode::InvalidRequest,
        _ => ErrorCode::Failed,
    };
    Response::error(code, error.localize())
}

/// Where `machine new --os` goes on a Mac.
#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq)]
pub(super) enum MacRoute {
    /// The path every host shares: a machine from `--from IMAGE`, or for
    /// macOS, Settings, where the user confirms the download.
    Shared,
    Linux,
    /// Windows and custom QEMU guests need Linux KVM.
    Unsupported,
}

#[cfg(target_os = "macos")]
pub(super) fn mac_route(
    os: sheprd_control_protocol::protocol::tabs::GuestOs,
    from_image: bool,
) -> MacRoute {
    use sheprd_control_protocol::protocol::tabs::GuestOs;
    if from_image {
        return MacRoute::Shared;
    }
    match os {
        GuestOs::Macos => MacRoute::Shared,
        GuestOs::Linux => MacRoute::Linux,
        GuestOs::Windows | GuestOs::Custom => MacRoute::Unsupported,
    }
}

/// Starts making Ubuntu (Wayland) machine `name` for the caller's window,
/// answering once the install is under way; Settings shows how far it got.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn begin_linux(caller: &Caller, name: Name, incoming: socket::Incoming, cx: &mut App) {
    let handle = match window_for(caller, cx) {
        Ok(handle) => handle,
        Err(response) => return incoming.respond(response),
    };
    let source = match handle.entity(cx) {
        Ok(entity) => entity.downgrade(),
        Err(_) => return incoming.respond(closed()),
    };
    let started = machine::install::begin_linux(
        name.clone(),
        machine::install::linux::DEFAULT_IMAGE_ID.to_owned(),
        source,
        cx,
    );
    incoming.respond(if started {
        Response::done(format!("Provisioning Linux machine {name}"))
    } else {
        Response::error(
            ErrorCode::Busy,
            "Another machine install is already running",
        )
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn new(
    caller: &Caller,
    name: Option<String>,
    from: Option<String>,
    os: Option<sheprd_control_protocol::protocol::tabs::GuestOs>,
    iso: Option<String>,
    incoming: socket::Incoming,
    cx: &mut App,
) {
    #[cfg(target_os = "linux")]
    use sheprd_control_protocol::protocol::tabs::GuestOs;

    // A Mac makes macOS in Settings and Ubuntu here; Windows and custom QEMU
    // machines need Linux KVM. `--from` wins over `--os`, as on Linux.
    #[cfg(target_os = "macos")]
    if let Some(guest_os) = os {
        match mac_route(guest_os, from.is_some()) {
            MacRoute::Shared => {}
            MacRoute::Linux => {
                let Some(name) = name else {
                    return incoming.respond(Response::error(
                        ErrorCode::InvalidRequest,
                        "Creating a machine with --os needs a name",
                    ));
                };
                let Some((name, incoming)) = named(name, incoming) else {
                    return;
                };
                return begin_linux(caller, name, incoming, cx);
            }
            MacRoute::Unsupported => {
                return incoming.respond(Response::error(
                    ErrorCode::Unsupported,
                    "Windows and custom QEMU machines need a Linux host with KVM; on a Mac use --os linux or --os macos",
                ));
            }
        }
    }
    if let Some(from) = from {
        let Some(name) = name else {
            return incoming.respond(Response::error(
                ErrorCode::InvalidRequest,
                "A machine made from an image needs a name",
            ));
        };
        let Some((name, incoming)) = named(name, incoming) else {
            return;
        };
        let Some((from, incoming)) = named(from, incoming) else {
            return;
        };
        let make = cx.background_executor().spawn(async move {
            image::create(&name, &from)?;
            Ok::<_, machine::Error>(name)
        });
        cx.spawn(async move |_: &mut gpui::AsyncApp| {
            incoming.respond(match make.await {
                Ok(name) => Response::done(format!("Made {name}")), // i18n: data
                Err(error) => refused(&error),
            });
        })
        .detach();
        return;
    }

    #[cfg(target_os = "linux")]
    if let Some(guest_os) = os {
        let Some(name) = name else {
            return incoming.respond(Response::error(
                ErrorCode::InvalidRequest,
                "Creating a machine with --os needs a name",
            ));
        };
        let Some((name, incoming)) = named(name, incoming) else {
            return;
        };
        match guest_os {
            GuestOs::Custom => {
                let iso_path = iso.map(std::path::PathBuf::from);
                let make = cx.background_executor().spawn(async move {
                    machine::install::custom::create(&name, iso_path)?;
                    Ok::<_, machine::Error>(name)
                });
                cx.spawn(async move |_: &mut gpui::AsyncApp| {
                    incoming.respond(match make.await {
                        Ok(name) => Response::done(format!(
                            "Made custom QEMU machine {name}; edit qemu.json in its folder to customize"
                        )),
                        Err(error) => refused(&error),
                    });
                })
                .detach();
                return;
            }
            GuestOs::Windows => {
                let Some(iso) = iso else {
                    return incoming.respond(Response::error(
                        ErrorCode::InvalidRequest,
                        "Creating a Windows VM requires --iso PATH",
                    ));
                };
                let iso_path = std::path::PathBuf::from(iso);
                let make = cx.background_executor().spawn(async move {
                    machine::install::windows::create(&name, &iso_path)?;
                    Ok::<_, machine::Error>(name)
                });
                cx.spawn(async move |_: &mut gpui::AsyncApp| {
                    incoming.respond(match make.await {
                        Ok(name) => Response::done(format!("Made Windows machine {name}")),
                        Err(error) => refused(&error),
                    });
                })
                .detach();
                return;
            }
            GuestOs::Linux => return begin_linux(caller, name, incoming, cx),
            GuestOs::Macos => {
                return incoming.respond(Response::error(
                    ErrorCode::Unsupported,
                    "Native macOS VMs need an Apple silicon Mac; use --os custom for a user-supplied QEMU profile",
                ));
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    let _ = iso;

    offer(caller, name, incoming, cx);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn image_list(incoming: socket::Incoming, cx: &mut App) {
    let read = cx.background_executor().spawn(async { image::list() });
    cx.spawn(async move |_: &mut gpui::AsyncApp| {
        incoming.respond(match read.await {
            Ok(images) => Response::Tab {
                reply: Reply::MachineImages {
                    images: images
                        .into_iter()
                        .map(|image| MachineImageInfo {
                            name: image.name.to_string(),
                            os: image.guest.os,
                            arch: image.guest.arch,
                            disk_bytes: image.disk_bytes,
                        })
                        .collect(),
                },
            },
            Err(error) => failed(&error),
        });
    })
    .detach();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn image_save(name: String, target: String, incoming: socket::Incoming, cx: &mut App) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    let Some((target, incoming)) = named(target, incoming) else {
        return;
    };
    let message = format!("Saved {name} as {target}"); // i18n: data
    machine::save_image(&name, target, cx, move |saved, _| {
        incoming.respond(match saved {
            Ok(()) => Response::done(message),
            Err(error) => refused(&error),
        });
    });
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(super) fn image_delete(
    caller: &Caller,
    name: String,
    incoming: socket::Incoming,
    cx: &mut App,
) {
    let Some((name, incoming)) = named(name, incoming) else {
        return;
    };
    let handle = match window_for(caller, cx) {
        Ok(handle) => handle,
        Err(response) => return incoming.respond(response),
    };
    let read = cx.background_executor().spawn(async { image::list() });
    cx.spawn(async move |cx: &mut gpui::AsyncApp| {
        let found = read
            .await
            .is_ok_and(|images| images.iter().any(|image| image.name == name));
        if !found {
            return incoming.respond(refused(&machine::Error::ImageNotFound(name)));
        }
        incoming.respond(
            cx.update(|cx| offer_settings(handle, Request::Delete(Asked::Image(name)), cx)),
        );
    })
    .detach();
}
