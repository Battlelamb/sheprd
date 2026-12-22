//! The app's connection to the machine service. It belongs to the main
//! thread, where XPC hands over answers and events.

use crate::machine::{Error, Result, vm};
use gpui::{App, AsyncApp};
use sheprd_vm::{
    Error as ServiceError,
    client::{Client, News},
    protocol::{Event, PROTOCOL, Reply, Request},
    service::{self, Service},
};
use std::{
    cell::{Cell, RefCell},
    os::fd::OwnedFd,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the service may take to start and answer.
const HELLO: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(10);

type Answer = (Reply, Option<OwnedFd>);

thread_local! {
    static CLIENT: RefCell<Option<Client>> = const { RefCell::new(None) };
    /// How often the service ended while the app was connected.
    static LOSSES: Cell<u64> = const { Cell::new(0) };
}

fn service() -> Result<Service> {
    let state = crate::preferences::state_dir().ok_or(Error::NoStateDir)?;
    Ok(Service::new(&state)?)
}

fn client() -> Result<Client> {
    if let Some(client) = CLIENT.with_borrow(Clone::clone) {
        return Ok(client);
    }
    let client = Client::open(service()?.label(), heard)?;
    CLIENT.set(Some(client.clone()));
    Ok(client)
}

fn heard(news: News) {
    // Frames go straight to the views: nothing else in the window changes.
    match news {
        News::Event {
            event: Event::Frame { name },
            surface: Some(surface),
            ..
        } => vm::show_frame(&name, &surface),
        News::Event {
            event: Event::Frame { .. },
            ..
        } => {}
        News::Event {
            event: event @ Event::Cursor { .. },
            picture,
            ..
        } => vm::show_cursor(&event, picture.as_deref()),
        News::Event {
            event: Event::Changed { machine },
            ..
        } => {
            if let Some(app) = vm::app() {
                app.update(|cx| vm::heard(&machine, cx));
            }
        }
        News::Lost { closed } => {
            LOSSES.set(LOSSES.get() + 1);
            if closed {
                CLIENT.take();
            }
            if let Some(app) = vm::app() {
                app.update(vm::service_lost);
            }
        }
    }
}

/// Sends what needs no answer.
pub(in crate::machine) fn send(request: &Request) {
    match client() {
        Ok(client) => client.send(request),
        Err(error) => tracing::warn!(%error, "Cannot reach the machine service"),
    }
}

/// Sends `request`; `done` hears what went wrong.
pub(super) fn tell(
    request: &Request,
    app: AsyncApp,
    done: impl FnOnce(Option<String>, &mut App) + 'static,
) {
    match client() {
        Ok(client) => client.request(request, move |answer| {
            let refusal = answer.err().map(|error| error.to_string());
            app.update(|cx| done(refusal, cx));
        }),
        // Later, as an answer would be: the caller may hold the app.
        Err(error) => {
            let waiter = app.clone();
            app.spawn(async move |_: &mut AsyncApp| {
                waiter.update(|cx| done(Some(error.to_string()), cx));
            })
            .detach();
        }
    }
}

/// Sends `request` and waits up to `limit` for the answer.
pub(super) async fn ask(request: &Request, limit: Duration, cx: &mut AsyncApp) -> Result<Answer> {
    let slot: Rc<Cell<Option<sheprd_vm::Result<Answer>>>> = Rc::default();
    let answer = slot.clone();
    client()?.request(request, move |result| answer.set(Some(result)));
    let start = Instant::now();
    loop {
        if let Some(answer) = slot.take() {
            return Ok(answer?);
        }
        if start.elapsed() > limit {
            return Err(ServiceError::TimedOut.into());
        }
        cx.background_executor().timer(POLL).await;
    }
}

/// Learns which machines the service has, as one may run since before the app
/// started. Nothing may start, delete, or copy a machine without asking
/// first. To `start` one, the service is also set up; otherwise a service
/// that is not there has no machines.
pub(in crate::machine) async fn adopt(start: bool, cx: &mut AsyncApp) -> Result<()> {
    // Tests have no machines, and must not reach the user's.
    if cfg!(test) {
        return Ok(());
    }
    let service = service()?;
    let background = cx.background_executor().clone();
    if start {
        let service = service.clone();
        background.spawn(async move { ensure(&service) }).await?;
    } else if !service.is_installed() {
        return Ok(());
    }
    let mut replaced = false;
    let mut tries = 0;
    let machines = loop {
        let losses = LOSSES.get();
        let answer = ask(&Request::Hello, HELLO, cx).await;
        // What a service that ended since said is no longer so.
        let answer = if LOSSES.get() == losses {
            answer
        } else {
            Err(ServiceError::Lost.into())
        };
        match answer {
            Ok((
                Reply::Hello {
                    protocol, machines, ..
                },
                _,
            )) if protocol == PROTOCOL || replaced => {
                break machines;
            }
            // Another version's service, kept by its machines. It saves them
            // as it ends, and they resume in this one.
            Ok((Reply::Hello { protocol, .. }, _)) => {
                tracing::info!(protocol, "Replacing another version's machine service");
                replaced = true;
                let service = service.clone();
                background
                    .spawn(async move {
                        service.stop()?;
                        ensure(&service)
                    })
                    .await?;
            }
            Ok(_) => return Err(ServiceError::Lost.into()),
            // It may have been exiting, idle, as this asked.
            Err(Error::Service(ServiceError::Lost)) if start && tries == 0 => tries += 1,
            Err(Error::Service(ServiceError::Lost)) if !start => return Ok(()),
            Err(error) => return Err(error),
        }
    };
    cx.update(|cx| {
        for machine in &machines {
            vm::heard(machine, cx);
        }
    });
    Ok(())
}

fn ensure(service: &Service) -> sheprd_vm::Result<()> {
    let program = std::env::current_exe()
        .ok()
        .and_then(|app| service::program(&app))
        .ok_or(ServiceError::NotBundled)?;
    service.ensure(&program)
}
