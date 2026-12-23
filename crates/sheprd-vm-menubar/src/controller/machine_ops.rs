//! Machine operations that can take a while, each run on a thread of its own.

use crate::{activity::BUTTON_OWNER, model::MenuAction};
use sheprd_machine_broker::{Backend, BrokerEngine};
use sheprd_machine_broker_client::{
    Client,
    protocol::{LeaseId, Owner, OwnerKind, Reply, Request},
};
use std::{path::PathBuf, sync::Arc};

pub(crate) const HUMAN_LEASE_TTL_SECONDS: u64 = 600;
/// The lease an operation holds only for itself. Starting a machine may take
/// 90 seconds; the broker keeps the lease while the operation runs.
const OPERATION_TTL_SECONDS: u64 = 60;

/// What an operation did, or why it did not.
pub(super) type Outcome = Result<Done, String>;

#[derive(Debug)]
pub(super) struct Done {
    pub(super) notice: String,
    /// A lease the person keeps after it.
    pub(super) lease: Option<(String, LeaseId)>,
}

/// Reaches the embedded broker, or the one behind the socket.
pub(super) struct Caller<B: Backend + 'static> {
    pub(super) engine: Option<Arc<BrokerEngine<B>>>,
    pub(super) socket_path: PathBuf,
}

impl<B: Backend + 'static> Caller<B> {
    pub(super) fn call(&self, request: Request) -> Result<Reply, String> {
        if let Some(engine) = &self.engine {
            return engine.handle(request).map_err(|error| error.to_string());
        }
        let mut client = Client::connect(&self.socket_path).map_err(|error| error.to_string())?;
        client.call(&request).map_err(|error| error.to_string())
    }
}

pub(super) fn human_owner() -> Owner {
    Owner {
        id: "vm-menubar".into(),
        label: "macOS Menu Bar".into(),
        kind: OwnerKind::Human,
        context: None,
    }
}

/// The person for as long as one button's work takes.
fn button_owner() -> Owner {
    Owner {
        id: BUTTON_OWNER.into(),
        ..human_owner()
    }
}

/// Runs `action` to its end. `held` is the person's lease on its machine.
pub(super) fn run<B: Backend + 'static>(
    caller: &Caller<B>,
    held: Option<LeaseId>,
    action: MenuAction,
) -> Outcome {
    match action {
        MenuAction::StartVm(name) => with_lease(caller, held, &name, "Started", |lease_id| {
            Request::Start { lease_id }
        }),
        MenuAction::SuspendVm(name) => with_lease(caller, held, &name, "Suspended", |lease_id| {
            Request::Suspend { lease_id }
        }),
        MenuAction::StopVm { name, force } => {
            let verb = if force { "Forced off" } else { "Shut down" };
            with_lease(caller, held, &name, verb, |lease_id| Request::Stop {
                lease_id,
                force,
            })
        }
        MenuAction::CreateVm { image, name, keep } => create(caller, image, name, keep),
        MenuAction::DeleteVm(name) => delete(caller, held, name),
        MenuAction::DuplicateVm { name, new_name } => {
            let request = |lease_id| Request::Fork {
                lease_id,
                name: new_name.clone(),
                owner: button_owner(),
                ttl_seconds: Some(OPERATION_TTL_SECONDS),
            };
            // The copy comes with a lease, which nobody needs.
            if let Reply::Claimed { lease } = leased(caller, held, &name, request)? {
                let _ = caller.call(Request::Release {
                    lease_id: lease.lease_id,
                });
            }
            Ok(Done::said(format!("Copied {name} as {new_name}")))
        }
        MenuAction::SaveImage { machine, image } => {
            let request = |lease_id| Request::Snapshot {
                lease_id,
                image: image.clone(),
            };
            leased(caller, held, &machine, request)?;
            Ok(Done::said(format!("Saved {machine} as the image {image}")))
        }
        MenuAction::DeleteImage(image) => {
            caller.call(Request::DeleteImage {
                owner: human_owner(),
                image: image.clone(),
            })?;
            Ok(Done::said(format!("Deleted the image {image}")))
        }
        other => Err(format!("{other:?} is not a machine operation")),
    }
}

impl Done {
    fn said(notice: String) -> Self {
        Self {
            notice,
            lease: None,
        }
    }
}

fn with_lease<B: Backend + 'static>(
    caller: &Caller<B>,
    held: Option<LeaseId>,
    name: &str,
    verb: &str,
    request: impl FnOnce(LeaseId) -> Request,
) -> Outcome {
    leased(caller, held, name, request)?;
    Ok(Done::said(format!("{verb} {name}")))
}

/// Calls `request` with the person's lease on `name`, or one of its own.
fn leased<B: Backend + 'static>(
    caller: &Caller<B>,
    held: Option<LeaseId>,
    name: &str,
    request: impl FnOnce(LeaseId) -> Request,
) -> Result<Reply, String> {
    if let Some(lease_id) = held {
        return caller.call(request(lease_id));
    }
    // Take over as the person for the operation alone, then let go.
    let lease_id = match caller.call(Request::TakeOver {
        machine: name.to_owned(),
        owner: button_owner(),
        ttl_seconds: Some(OPERATION_TTL_SECONDS),
        keep_machine: false,
        keep_driver: true,
    })? {
        Reply::Claimed { lease } => lease.lease_id,
        _ => return Err("unexpected take_over reply".into()),
    };
    let result = caller.call(request(lease_id.clone()));
    let _ = caller.call(Request::Release { lease_id });
    result
}

/// Makes `name`, and starts it when a slot is free.
fn create<B: Backend + 'static>(
    caller: &Caller<B>,
    image: String,
    name: String,
    keep: bool,
) -> Outcome {
    let made = caller.call(Request::CreateMachine {
        owner: human_owner(),
        image,
        name: name.clone(),
        disposable: !keep,
        ttl_seconds: Some(HUMAN_LEASE_TTL_SECONDS),
    })?;
    let Reply::Claimed { lease } = made else {
        return Err("unexpected reply to create_machine".into());
    };
    let lease_id = lease.lease_id;
    let room = matches!(
        caller.call(Request::Capacity),
        Ok(Reply::Capacity { capacity }) if capacity.available > 0
    );
    let started = room.then(|| {
        caller.call(Request::Start {
            lease_id: lease_id.clone(),
        })
    });
    let notice = match started {
        Some(Ok(_)) => format!("Made and started {name}"),
        Some(Err(error)) => format!("Made {name}, but it did not start: {error}"),
        None => format!("Made {name}. Start it when a slot is free."),
    };
    if keep {
        let _ = caller.call(Request::Release { lease_id });
        return Ok(Done::said(notice));
    }
    // Letting go of a temporary machine would delete it.
    Ok(Done {
        notice,
        lease: Some((name, lease_id)),
    })
}

fn delete<B: Backend + 'static>(
    caller: &Caller<B>,
    held: Option<LeaseId>,
    name: String,
) -> Outcome {
    let done = Done::said(format!("Deleted {name}"));
    if let Some(lease_id) = held
        && let Reply::Released { deleted: true, .. } = caller.call(Request::Release { lease_id })?
    {
        // It was temporary, so letting go was enough.
        return Ok(done);
    }
    caller.call(Request::DeleteMachine {
        owner: human_owner(),
        machine: name,
    })?;
    Ok(done)
}
