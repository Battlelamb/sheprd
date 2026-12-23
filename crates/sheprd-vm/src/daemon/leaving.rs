//! Ending the service on launchd's word, as when the user logs out: each
//! machine is saved, or shut down where its guest cannot be.
#![allow(unsafe_code)]

use super::{LEAVING, ended, installs, is_running, machine::Machine, machines};
use crate::{service::EXIT_TIMEOUT, xpc};
use block2::{Block, RcBlock};
use dispatch2::DispatchQueue;
use std::{
    collections::HashMap,
    ffi::{c_int, c_void},
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(100);
/// Within launchd's patience, which ends in a kill.
const LIMIT: Duration = Duration::from_secs(EXIT_TIMEOUT - 10);
/// How long a guest gets to shut down before it is stopped.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(15);
const SIGTERM: c_int = 15;
const SIG_IGN: usize = 1;

#[repr(C)]
struct SourceType {
    _private: [u8; 0],
}

unsafe extern "C" {
    static _dispatch_source_type_signal: SourceType;
    fn dispatch_source_create(
        kind: *const SourceType,
        handle: usize,
        mask: usize,
        queue: *const DispatchQueue,
    ) -> *mut c_void;
    fn dispatch_source_set_event_handler(source: *mut c_void, handler: &Block<dyn Fn()>);
    fn dispatch_resume(object: *mut c_void);
    fn signal(signal: c_int, handler: usize) -> usize;
}

/// Hears `SIGTERM` on the main queue rather than dying of it.
pub(super) fn install() {
    let block = RcBlock::new(|| {
        if !LEAVING.replace(true) {
            tracing::info!("Told to end");
            installs::cancel_all();
            let mut farewell = Farewell::default();
            farewell.step();
            wait(farewell);
        }
    });
    // SAFETY: the source is never released, so it lives as long as the
    // process; dispatch copies the block and runs it on the main queue.
    unsafe {
        signal(SIGTERM, SIG_IGN);
        let source = dispatch_source_create(
            &raw const _dispatch_source_type_signal,
            SIGTERM.unsigned_abs() as usize,
            0,
            DispatchQueue::main(),
        );
        if source.is_null() {
            return tracing::error!("Cannot listen for launchd's signal");
        }
        dispatch_source_set_event_handler(source, &block);
        dispatch_resume(source);
    }
}

fn wait(mut farewell: Farewell) {
    if ended() || farewell.since.elapsed() > LIMIT {
        std::process::exit(0);
    }
    xpc::after(POLL, move || {
        farewell.step();
        wait(farewell);
    });
}

/// What was asked of each machine so far.
struct Farewell {
    since: Instant,
    asked: HashMap<String, Instant>,
}

impl Default for Farewell {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            asked: HashMap::new(),
        }
    }
}

/// What ends a running machine next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Suspend,
    ShutDown,
    Stop,
    Wait,
}

/// The step for a running machine that was first asked to end `asked` ago. A
/// machine that runs again after a save was asked of it could not be saved.
fn next(saves: bool, asked: Option<Duration>) -> Step {
    match (saves, asked) {
        (true, None) => Step::Suspend,
        (false, None) => Step::ShutDown,
        (false, Some(asked)) if asked < SHUTDOWN_GRACE => Step::Wait,
        (_, Some(_)) => Step::Stop,
    }
}

impl Farewell {
    fn step(&mut self) {
        // One on its way up, or being saved already, is waited for.
        for machine in machines().iter().filter(|machine| is_running(machine)) {
            let asked = self.asked.get(machine.name()).map(Instant::elapsed);
            let step = next(machine.saves(), asked);
            if step != Step::Wait {
                self.asked
                    .entry(machine.name().to_owned())
                    .or_insert_with(Instant::now);
            }
            take(step, machine);
        }
    }
}

fn take(step: Step, machine: &std::rc::Rc<Machine>) {
    let name = machine.name().to_owned();
    let note = move |result: Result<(), String>| {
        if let Err(message) = result {
            tracing::warn!(name, message, ?step, "Cannot end a machine");
        }
    };
    match step {
        Step::Suspend => machine.suspend(note),
        Step::Stop => machine.stop(note),
        Step::ShutDown => note(machine.shut_down()),
        Step::Wait => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_is_saved_and_stopped_only_if_that_fails() {
        assert_eq!(next(true, None), Step::Suspend);
        assert_eq!(next(true, Some(Duration::ZERO)), Step::Stop);
    }

    #[test]
    fn a_guest_that_cannot_be_saved_gets_time_to_shut_down() {
        assert_eq!(next(false, None), Step::ShutDown);
        assert_eq!(next(false, Some(Duration::from_secs(1))), Step::Wait);
        assert_eq!(next(false, Some(SHUTDOWN_GRACE)), Step::Stop);
    }
}
